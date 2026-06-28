use crate::error::SciError;
use crate::palette;
use crate::pic::PicScreens;

// PIC opcodes
const PIC_OP_SET_COLOR: u8 = 0xF0;
const PIC_OP_DISABLE_VISUAL: u8 = 0xF1;
const PIC_OP_SET_PRIORITY: u8 = 0xF2;
const PIC_OP_DISABLE_PRIORITY: u8 = 0xF3;
const PIC_OP_SHORT_PATTERNS: u8 = 0xF4;
const PIC_OP_MEDIUM_LINES: u8 = 0xF5;
const PIC_OP_LONG_LINES: u8 = 0xF6;
const PIC_OP_SHORT_LINES: u8 = 0xF7;
const PIC_OP_FILL: u8 = 0xF8;
const PIC_OP_SET_PATTERN: u8 = 0xF9;
const PIC_OP_ABSOLUTE_PATTERN: u8 = 0xFA;
const PIC_OP_SET_CONTROL: u8 = 0xFB;
const PIC_OP_DISABLE_CONTROL: u8 = 0xFC;
const PIC_OP_MEDIUM_PATTERNS: u8 = 0xFD;
const PIC_OP_OPX: u8 = 0xFE;
const PIC_OP_TERMINATE: u8 = 0xFF;

/// Drawing state for the vector engine.
pub struct DrawState {
    pub visual_color: u8,
    pub priority_color: u8,
    pub control_color: u8,
    pub visual_enabled: bool,
    pub priority_enabled: bool,
    pub control_enabled: bool,
    pub pattern_code: u8,
    pub is_ega: bool,
    /// EGA dither pairs: for each visual color index, (color1, color2)
    pub ega_dither: [(u8, u8); 256],
}

impl DrawState {
    pub fn new_ega() -> Self {
        Self {
            visual_color: 0,
            priority_color: 0,
            control_color: 0,
            visual_enabled: false,
            priority_enabled: false,
            control_enabled: false,
            pattern_code: 0,
            is_ega: true,
            ega_dither: palette::EGA_DITHER_DEFAULT,
        }
    }

    pub fn new_vga() -> Self {
        Self {
            visual_color: 0,
            priority_color: 0,
            control_color: 0,
            visual_enabled: false,
            priority_enabled: false,
            control_enabled: false,
            pattern_code: 0,
            is_ega: false,
            ega_dither: palette::EGA_DITHER_DEFAULT,
        }
    }

    fn pattern_size(&self) -> u8 {
        self.pattern_code & 0x07
    }

    fn pattern_is_rect(&self) -> bool {
        self.pattern_code & 0x10 != 0
    }

    fn pattern_use_texture(&self) -> bool {
        self.pattern_code & 0x20 != 0
    }
}

/// A simple byte reader with position tracking.
struct PicReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PicReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_byte(&mut self) -> Result<u8, SciError> {
        if self.pos >= self.data.len() {
            return Err(SciError::InvalidPic("Unexpected end of PIC data".into()));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn peek_byte(&self) -> Option<u8> {
        if self.pos < self.data.len() {
            Some(self.data[self.pos])
        } else {
            None
        }
    }

    fn has_data(&self) -> bool {
        self.pos < self.data.len()
    }

    /// Read absolute coordinates (3 bytes).
    /// prefix byte contains high bits: x = ((prefix & 0xF0) << 4) | low_x, y = ((prefix & 0x0F) << 8) | low_y
    fn read_abs_coords(&mut self) -> Result<(i32, i32), SciError> {
        let prefix = self.read_byte()?;
        let low_x = self.read_byte()?;
        let low_y = self.read_byte()?;
        let x = (((prefix as u16 & 0xF0) << 4) | low_x as u16) as i32;
        let y = (((prefix as u16 & 0x0F) << 8) | low_y as u16) as i32;
        Ok((x, y))
    }

    /// Read relative coordinates (1 byte).
    /// Upper nibble = dx (bit 7 = sign, bits 4-6 = magnitude)
    /// Lower nibble = dy (bit 3 = sign, bits 0-2 = magnitude)
    fn read_rel_coords(&mut self, cur_x: i32, cur_y: i32) -> Result<(i32, i32), SciError> {
        let b = self.read_byte()?;
        let mut dx = ((b >> 4) & 0x07) as i32;
        if b & 0x80 != 0 {
            dx = -dx;
        }
        let mut dy = (b & 0x07) as i32;
        if b & 0x08 != 0 {
            dy = -dy;
        }
        Ok((cur_x + dx, cur_y + dy))
    }

    /// Read medium-format coordinates (2 bytes relative to current position).
    /// First byte = Y delta, second byte = X delta.
    /// Bit 7 of each = sign (1 = negative), bits 0-6 = magnitude.
    fn read_medium_coords(&mut self, cur_x: i32, cur_y: i32) -> Result<(i32, i32), SciError> {
        let y_byte = self.read_byte()?;
        let x_byte = self.read_byte()?;

        let dy = if y_byte & 0x80 != 0 {
            -((y_byte & 0x7F) as i32)
        } else {
            y_byte as i32
        };

        let dx = if x_byte & 0x80 != 0 {
            -((x_byte & 0x7F) as i32)
        } else {
            x_byte as i32
        };

        Ok((cur_x + dx, cur_y + dy))
    }
}

/// Texture pattern table from ScummVM - used for textured circle/rect patterns.
const PATTERN_TEXTURES: [u8; 32] = [
    0x20, 0x94, 0x02, 0x24, 0x90, 0x82, 0xA4, 0xA2, 0x82, 0x09, 0x0A, 0x22, 0x12, 0x10, 0x42,
    0x14, 0x91, 0x4A, 0x91, 0x11, 0x08, 0x12, 0x25, 0x10, 0x22, 0xA8, 0x14, 0x24, 0x00, 0x50,
    0x24, 0x04,
];

/// Circle pattern sizes (diameter data for each pattern size 0-7).
/// Each entry is a list of half-widths for each row from center.
const CIRCLE_PATTERNS: [&[u8]; 8] = [
    &[0],                                           // size 0: single pixel
    &[1, 0],                                        // size 1
    &[1, 1, 0],                                     // size 2
    &[2, 2, 1, 0],                                  // size 3
    &[2, 2, 2, 1, 0],                               // size 4
    &[3, 3, 2, 2, 1, 0],                            // size 5
    &[3, 3, 3, 2, 2, 1, 0],                         // size 6
    &[4, 4, 3, 3, 2, 2, 1, 0],                      // size 7
];

/// Draw all vector data from the PIC opcode stream.
pub fn draw_vector_data(
    data: &[u8],
    screens: &mut PicScreens,
    state: &mut DrawState,
) -> Result<(), SciError> {
    let mut reader = PicReader::new(data);

    

    while reader.has_data() {
        let opcode = reader.read_byte()?;

        if opcode >= 0xF0 {
            
        }

        match opcode {
            PIC_OP_SET_COLOR => {
                let color = reader.read_byte()?;
                state.visual_color = color;
                state.visual_enabled = true;
            }
            PIC_OP_DISABLE_VISUAL => {
                state.visual_enabled = false;
            }
            PIC_OP_SET_PRIORITY => {
                let priority = reader.read_byte()? & 0x0F;
                state.priority_color = priority;
                state.priority_enabled = true;
            }
            PIC_OP_DISABLE_PRIORITY => {
                state.priority_enabled = false;
            }
            PIC_OP_SET_CONTROL => {
                let control = reader.read_byte()? & 0x0F;
                state.control_color = control;
                state.control_enabled = true;
            }
            PIC_OP_DISABLE_CONTROL => {
                state.control_enabled = false;
            }
            PIC_OP_SET_PATTERN => {
                state.pattern_code = reader.read_byte()?;
            }
            PIC_OP_LONG_LINES => {
                draw_long_lines(&mut reader, screens, state)?;
            }
            PIC_OP_SHORT_LINES => {
                draw_short_lines(&mut reader, screens, state)?;
            }
            PIC_OP_MEDIUM_LINES => {
                draw_medium_lines(&mut reader, screens, state)?;
            }
            PIC_OP_FILL => {
                draw_fills(&mut reader, screens, state)?;
            }
            PIC_OP_SHORT_PATTERNS => {
                draw_short_patterns(&mut reader, screens, state)?;
            }
            PIC_OP_MEDIUM_PATTERNS => {
                draw_medium_patterns(&mut reader, screens, state)?;
            }
            PIC_OP_ABSOLUTE_PATTERN => {
                draw_absolute_patterns(&mut reader, screens, state)?;
            }
            PIC_OP_OPX => {
                handle_opx(&mut reader, screens, state)?;
            }
            PIC_OP_TERMINATE => {
                break;
            }
            _ => {
                break;
            }
        }
    }

    Ok(())
}

/// Draw lines with absolute coordinates (0xF6).
fn draw_long_lines(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &DrawState,
) -> Result<(), SciError> {
    let (mut x, mut y) = reader.read_abs_coords()?;

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        let (x2, y2) = reader.read_abs_coords()?;
        draw_line(screens, state, x, y, x2, y2);
        x = x2;
        y = y2;
    }

    Ok(())
}

/// Draw lines with relative coordinates (0xF7).
fn draw_short_lines(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &DrawState,
) -> Result<(), SciError> {
    let (mut x, mut y) = reader.read_abs_coords()?;

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        let (x2, y2) = reader.read_rel_coords(x, y)?;
        draw_line(screens, state, x, y, x2, y2);
        x = x2;
        y = y2;
    }

    Ok(())
}

/// Draw lines with medium-format coordinates (0xF5).
fn draw_medium_lines(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &DrawState,
) -> Result<(), SciError> {
    let (mut x, mut y) = reader.read_abs_coords()?;

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        let (x2, y2) = reader.read_medium_coords(x, y)?;
        draw_line(screens, state, x, y, x2, y2);
        x = x2;
        y = y2;
    }

    Ok(())
}

/// Flood fill operations (0xF8).
fn draw_fills(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &DrawState,
) -> Result<(), SciError> {
    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        let (x, y) = reader.read_abs_coords()?;
        flood_fill(screens, state, x, y);
    }

    Ok(())
}

/// Pattern drawing with relative coordinates (0xF4).
fn draw_short_patterns(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &mut DrawState,
) -> Result<(), SciError> {
    let (mut x, mut y) = reader.read_abs_coords()?;

    if state.pattern_use_texture() {
        let _texture = reader.read_byte()?;
    }
    draw_pattern(screens, state, x, y);

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        if state.pattern_use_texture() {
            let _texture = reader.read_byte()?;
        }
        let (x2, y2) = reader.read_rel_coords(x, y)?;
        draw_pattern(screens, state, x2, y2);
        x = x2;
        y = y2;
    }

    Ok(())
}

/// Pattern drawing with medium coordinates (0xFD).
fn draw_medium_patterns(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &mut DrawState,
) -> Result<(), SciError> {
    let (mut x, mut y) = reader.read_abs_coords()?;

    if state.pattern_use_texture() {
        let _texture = reader.read_byte()?;
    }
    draw_pattern(screens, state, x, y);

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        if state.pattern_use_texture() {
            let _texture = reader.read_byte()?;
        }
        let (x2, y2) = reader.read_medium_coords(x, y)?;
        draw_pattern(screens, state, x2, y2);
        x = x2;
        y = y2;
    }

    Ok(())
}

/// Pattern drawing with absolute coordinates (0xFA).
fn draw_absolute_patterns(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &mut DrawState,
) -> Result<(), SciError> {
    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        if state.pattern_use_texture() {
            let _texture = reader.read_byte()?;
        }
        let (x, y) = reader.read_abs_coords()?;
        draw_pattern(screens, state, x, y);
    }

    Ok(())
}

/// Handle extended opcodes (0xFE).
fn handle_opx(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    state: &mut DrawState,
) -> Result<(), SciError> {
    let sub_opcode = reader.read_byte()?;

    if state.is_ega {
        handle_opx_ega(reader, state, sub_opcode)
    } else {
        handle_opx_vga(reader, screens, state, sub_opcode)
    }
}

/// Handle EGA extended opcodes.
fn handle_opx_ega(
    reader: &mut PicReader,
    state: &mut DrawState,
    sub_opcode: u8,
) -> Result<(), SciError> {
    match sub_opcode {
        0x00 => {
            // Set palette entry: index(1) + color(1)
            let index = reader.read_byte()?;
            let color = reader.read_byte()?;
            if (index as usize) < state.ega_dither.len() {
                // In EGA mode, each palette entry is a dither pair
                let c1 = color & 0x0F;
                let c2 = (color >> 4) & 0x0F;
                state.ega_dither[index as usize] = (c1, c2);
            }
        }
        0x01 => {
            // Set full palette: 40 bytes of dither pairs
            for i in 0..40 {
                let color = reader.read_byte()?;
                let c1 = color & 0x0F;
                let c2 = (color >> 4) & 0x0F;
                state.ega_dither[i] = (c1, c2);
            }
        }
        _ => {
            // Unknown EGA OPX sub-opcode - skip
        }
    }
    Ok(())
}

/// Handle VGA extended opcodes.
fn handle_opx_vga(
    reader: &mut PicReader,
    screens: &mut PicScreens,
    _state: &mut DrawState,
    sub_opcode: u8,
) -> Result<(), SciError> {
    match sub_opcode {
        0x00 => {
            // Set palette entries: skip non-opcode bytes until next opcode
            while let Some(b) = reader.peek_byte() {
                if b >= 0xF0 {
                    break;
                }
                reader.read_byte()?;
            }
        }
        0x01 => {
            // Embedded view (CEL): 3 bytes coords + 2 bytes size + cel data
            let (x, y) = reader.read_abs_coords()?;
            let size_lo = reader.read_byte()? as usize;
            let size_hi = reader.read_byte()? as usize;
            let size = size_lo | (size_hi << 8);
            let cel_start = reader.pos;
            // The CEL data starts 8 bytes into the size block
            // (the size includes a small header before the actual pixel data)
            draw_embedded_cel(reader.data, cel_start, size, x, y, screens);
            // Skip past the cel data
            reader.pos = (cel_start + size).min(reader.data.len());
        }
        0x02 => {
            // Set palette from embedded data.
            // Format: 256-byte mapping table + 4-byte timestamp + 256 entries of (used(1) + R(1) + G(1) + B(1))
            // Skip the 256-byte mapping table
            for _ in 0..256 {
                reader.read_byte()?;
            }

            // Skip 4-byte timestamp
            for _ in 0..4 {
                reader.read_byte()?;
            }

            // Read 256 palette entries (used + RGB)
            for i in 0..256 {
                if !reader.has_data() {
                    break;
                }
                let used = reader.read_byte()?;
                let r = reader.read_byte()?;
                let g = reader.read_byte()?;
                let b = reader.read_byte()?;
                if used != 0 {
                    screens.palette[i * 3] = r;
                    screens.palette[i * 3 + 1] = g;
                    screens.palette[i * 3 + 2] = b;
                }
            }
        }
        0x03 => {
            // Priority table equidistant: 4 bytes (2 u16 LE values)
            for _ in 0..4 {
                reader.read_byte()?;
            }
        }
        0x04 => {
            // Priority table explicit: 14 bytes of priority band data
            for _ in 0..14 {
                reader.read_byte()?;
            }
        }
        _ => {
            // Unknown VGA OPX sub-opcode - skip
        }
    }
    Ok(())
}

/// Draw a line using Bresenham's algorithm on all enabled screens.
fn draw_line(screens: &mut PicScreens, state: &DrawState, x1: i32, y1: i32, x2: i32, y2: i32) {
    let dx = (x2 - x1).abs();
    let dy = (y2 - y1).abs();
    let sx = if x1 < x2 { 1 } else { -1 };
    let sy = if y1 < y2 { 1 } else { -1 };
    let mut err = dx - dy;
    let mut x = x1;
    let mut y = y1;

    loop {
        put_pixel(screens, state, x, y);

        if x == x2 && y == y2 {
            break;
        }

        let e2 = 2 * err;
        if e2 > -dy {
            err -= dy;
            x += sx;
        }
        if e2 < dx {
            err += dx;
            y += sy;
        }
    }
}

/// Put a single pixel on all enabled screens.
fn put_pixel(screens: &mut PicScreens, state: &DrawState, x: i32, y: i32) {
    if x < 0 || y < 0 || x >= screens.width as i32 || y >= screens.height as i32 {
        return;
    }

    let idx = y as usize * screens.width + x as usize;

    if state.visual_enabled {
        if state.is_ega {
            let (c1, c2) = state.ega_dither[state.visual_color as usize];
            // Checkerboard dither pattern
            if (x + y) % 2 == 0 {
                screens.visual[idx] = c1;
            } else {
                screens.visual[idx] = c2;
            }
        } else {
            screens.visual[idx] = state.visual_color;
        }
    }

    if state.priority_enabled {
        screens.priority[idx] = state.priority_color;
    }

    if state.control_enabled {
        screens.control[idx] = state.control_color;
    }
}

/// Stack-based flood fill on all enabled screens.
fn flood_fill(screens: &mut PicScreens, state: &DrawState, start_x: i32, start_y: i32) {
    if start_x < 0
        || start_y < 0
        || start_x >= screens.width as i32
        || start_y >= screens.height as i32
    {
        return;
    }

    let w = screens.width;
    let h = screens.height;

    // Determine which screen to use as the fill boundary.
    // The fill uses the visual screen as boundary in EGA mode,
    // or whichever screen is enabled.
    // Standard approach: fill on visual screen bounded by non-white pixels,
    // fill on priority screen bounded by non-zero pixels,
    // fill on control screen bounded by non-zero pixels.

    if state.visual_enabled {
        let target_color = if state.is_ega {
            // In EGA, white is color 15 (0x0F)
            15u8
        } else {
            // In VGA, white is 0xFF
            0xFF
        };

        let start_idx = start_y as usize * w + start_x as usize;
        // Only fill if the starting pixel is the "empty" color
        if screens.visual[start_idx] != target_color {
            // Don't fill - already filled or not a fillable area
        } else {
            let fill_color_1;
            let fill_color_2;
            if state.is_ega {
                let (c1, c2) = state.ega_dither[state.visual_color as usize];
                fill_color_1 = c1;
                fill_color_2 = c2;
            } else {
                fill_color_1 = state.visual_color;
                fill_color_2 = state.visual_color;
            }

            // Scanline-based flood fill
            let mut stack: Vec<(i32, i32)> = vec![(start_x, start_y)];
            let mut visited = vec![false; w * h];

            while let Some((x, y)) = stack.pop() {
                if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    continue;
                }
                let idx = y as usize * w + x as usize;
                if visited[idx] {
                    continue;
                }
                if screens.visual[idx] != target_color {
                    continue;
                }

                visited[idx] = true;

                // Apply fill
                if (x + y) % 2 == 0 {
                    screens.visual[idx] = fill_color_1;
                } else {
                    screens.visual[idx] = fill_color_2;
                }

                if state.priority_enabled {
                    screens.priority[idx] = state.priority_color;
                }
                if state.control_enabled {
                    screens.control[idx] = state.control_color;
                }

                // No diagonal fills - only 4-connected
                stack.push((x + 1, y));
                stack.push((x - 1, y));
                stack.push((x, y + 1));
                stack.push((x, y - 1));
            }
        }
    } else if state.priority_enabled {
        // Fill on priority screen only
        let start_idx = start_y as usize * w + start_x as usize;
        if screens.priority[start_idx] != 0 {
            return;
        }

        let mut stack: Vec<(i32, i32)> = vec![(start_x, start_y)];
        let mut visited = vec![false; w * h];

        while let Some((x, y)) = stack.pop() {
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let idx = y as usize * w + x as usize;
            if visited[idx] || screens.priority[idx] != 0 {
                continue;
            }
            visited[idx] = true;
            screens.priority[idx] = state.priority_color;

            if state.control_enabled {
                screens.control[idx] = state.control_color;
            }

            stack.push((x + 1, y));
            stack.push((x - 1, y));
            stack.push((x, y + 1));
            stack.push((x, y - 1));
        }
    } else if state.control_enabled {
        // Fill on control screen only
        let start_idx = start_y as usize * w + start_x as usize;
        if screens.control[start_idx] != 0 {
            return;
        }

        let mut stack: Vec<(i32, i32)> = vec![(start_x, start_y)];
        let mut visited = vec![false; w * h];

        while let Some((x, y)) = stack.pop() {
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let idx = y as usize * w + x as usize;
            if visited[idx] || screens.control[idx] != 0 {
                continue;
            }
            visited[idx] = true;
            screens.control[idx] = state.control_color;

            stack.push((x + 1, y));
            stack.push((x - 1, y));
            stack.push((x, y + 1));
            stack.push((x, y - 1));
        }
    }
}

/// Draw a pattern (circle or rectangle) at the given position.
fn draw_pattern(screens: &mut PicScreens, state: &DrawState, cx: i32, cy: i32) {
    let size = state.pattern_size() as i32;

    if state.pattern_is_rect() {
        // Rectangle pattern
        for dy in -size..=size {
            for dx in -size..=size {
                let px = cx + dx;
                let py = cy + dy;
                if !state.pattern_use_texture() || should_draw_texture(px, py, state.pattern_code) {
                    put_pixel(screens, state, px, py);
                }
            }
        }
    } else {
        // Circle pattern
        if size as usize >= CIRCLE_PATTERNS.len() {
            return;
        }
        let pattern = CIRCLE_PATTERNS[size as usize];

        // Draw from center outward
        for (row, &half_width) in pattern.iter().enumerate() {
            let hw = half_width as i32;
            for dx in -hw..=hw {
                // Draw above and below center
                if row == 0 {
                    let px = cx + dx;
                    let py = cy;
                    if !state.pattern_use_texture()
                        || should_draw_texture(px, py, state.pattern_code)
                    {
                        put_pixel(screens, state, px, py);
                    }
                } else {
                    let r = row as i32;
                    for &dy in &[-r, r] {
                        let px = cx + dx;
                        let py = cy + dy;
                        if !state.pattern_use_texture()
                            || should_draw_texture(px, py, state.pattern_code)
                        {
                            put_pixel(screens, state, px, py);
                        }
                    }
                }
            }
        }
    }
}

/// Determine if a pixel should be drawn based on the texture pattern.
fn should_draw_texture(x: i32, y: i32, pattern_code: u8) -> bool {
    // Use the pattern_code to select a texture entry
    let texture_idx = (pattern_code >> 1) & 0x0F;
    let texture = PATTERN_TEXTURES[texture_idx as usize];

    // Use x,y position to index into the 8-bit texture
    let bit = ((y.unsigned_abs() % 4) * 2 + (x.unsigned_abs() % 2)) as u8;
    texture & (1 << bit) != 0
}

/// Draw an embedded CEL (bitmap) from within the PIC vector data.
///
/// CEL header (8 bytes at cel_start):
///   [0-1]: width (u16 LE)
///   [2-3]: height (u16 LE)
///   [4-5]: displacement (ignored)
///   [6]:   clear color (transparency)
///   [7]:   compress flag
///
/// RLE pixel data starts at cel_start + 8.
/// RLE control byte format:
///   bit 7 set: run-length encoded
///     bit 6 set: fill with clear color, length = control & 0x3F
///     bit 6 clear: fill with next literal byte, length = control & 0x3F
///   bit 7 clear: literal run, length = control byte
fn draw_embedded_cel(
    data: &[u8],
    cel_start: usize,
    size: usize,
    disp_x: i32,
    disp_y: i32,
    screens: &mut PicScreens,
) {
    if cel_start + 8 > data.len() || size < 8 {
        return;
    }

    let width = u16::from_le_bytes([data[cel_start], data[cel_start + 1]]) as usize;
    let height = u16::from_le_bytes([data[cel_start + 2], data[cel_start + 3]]) as usize;
    let clear_color = data[cel_start + 6];

    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return;
    }

    // Decode the RLE data into a pixel buffer
    let rle_start = cel_start + 8;
    let rle_end = (cel_start + size).min(data.len());
    let rle_data = &data[rle_start..rle_end];

    let mut pixels = vec![clear_color; width * height];
    let mut rle_pos = 0usize;
    let mut pix_pos = 0usize;
    let total_pixels = width * height;

    while pix_pos < total_pixels && rle_pos < rle_data.len() {
        let control = rle_data[rle_pos];
        rle_pos += 1;

        if control & 0x80 != 0 {
            // Run-length encoded
            let length = (control & 0x3F) as usize;
            if control & 0x40 != 0 {
                // Fill with clear color
                for _ in 0..length {
                    if pix_pos >= total_pixels {
                        break;
                    }
                    pixels[pix_pos] = clear_color;
                    pix_pos += 1;
                }
            } else {
                // Fill with next literal byte
                if rle_pos >= rle_data.len() {
                    break;
                }
                let fill_byte = rle_data[rle_pos];
                rle_pos += 1;
                for _ in 0..length {
                    if pix_pos >= total_pixels {
                        break;
                    }
                    pixels[pix_pos] = fill_byte;
                    pix_pos += 1;
                }
            }
        } else {
            // Literal run
            let length = control as usize;
            for _ in 0..length {
                if pix_pos >= total_pixels || rle_pos >= rle_data.len() {
                    break;
                }
                pixels[pix_pos] = rle_data[rle_pos];
                rle_pos += 1;
                pix_pos += 1;
            }
        }
    }

    // Blit the decoded pixels onto the visual screen
    for row in 0..height {
        for col in 0..width {
            let px = disp_x + col as i32;
            let py = disp_y + row as i32;

            let src_idx = row * width + col;
            let color = pixels[src_idx];

            if color == clear_color {
                continue;
            }

            if px >= 0
                && py >= 0
                && (px as usize) < screens.width
                && (py as usize) < screens.height
            {
                let dst_idx = py as usize * screens.width + px as usize;
                screens.visual[dst_idx] = color;
            }
        }
    }
}
