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
    /// Y: bit 7 = sign (1 = negative), bits 0-6 = magnitude.
    /// X: bit 7 = sign (1 = negative), magnitude = 128 - (bits 0-6).
    fn read_medium_coords(&mut self, cur_x: i32, cur_y: i32) -> Result<(i32, i32), SciError> {
        let y_byte = self.read_byte()?;
        let x_byte = self.read_byte()?;

        let dy = if y_byte & 0x80 != 0 {
            -((y_byte & 0x7F) as i32)
        } else {
            y_byte as i32
        };

        let dx = if x_byte & 0x80 != 0 {
            -((128 - (x_byte & 0x7F) as i32))
        } else {
            x_byte as i32
        };

        Ok((cur_x + dx, cur_y + dy))
    }
}

/// Circle pattern bitmaps from ScummVM (vectorPatternCircles).
/// Each entry is a bitmap where each bit indicates whether to draw that pixel.
/// Bits are read LSB-first across rows from top-left to bottom-right.
const CIRCLE_BITMAPS: [&[u8]; 8] = [
    &[0x01],
    &[0x72, 0x02],
    &[0xCE, 0xF7, 0x7D, 0x0E],
    &[0x1C, 0x3E, 0x7F, 0x7F, 0x7F, 0x3E, 0x1C, 0x00],
    &[0x38, 0xF8, 0xF3, 0xDF, 0x7F, 0xFF, 0xFD, 0xF7, 0x9F, 0x3F, 0x38],
    &[0x70, 0xC0, 0x1F, 0xFE, 0xE3, 0x3F, 0xFF, 0xF7, 0x7F, 0xFF, 0xE7,
      0x3F, 0xFE, 0xC3, 0x1F, 0xF8, 0x00],
    &[0xF0, 0x01, 0xFF, 0xE1, 0xFF, 0xF8, 0x3F, 0xFF, 0xDF, 0xFF, 0xF7,
      0xFF, 0xFD, 0x7F, 0xFF, 0x9F, 0xFF, 0xE3, 0xFF, 0xF0, 0x1F, 0xF0,
      0x01],
    &[0xE0, 0x03, 0xF8, 0x0F, 0xFC, 0x1F, 0xFE, 0x3F, 0xFE, 0x3F, 0xFF,
      0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFE, 0x3F,
      0xFE, 0x3F, 0xFC, 0x1F, 0xF8, 0x0F, 0xE0, 0x03],
];

/// Texture pattern offset table from ScummVM (vectorPatternTextureOffset).
const PATTERN_TEXTURE_OFFSET: [u8; 128] = [
    0x00, 0x18, 0x30, 0xc4, 0xdc, 0x65, 0xeb, 0x48,
    0x60, 0xbd, 0x89, 0x04, 0x0a, 0xf4, 0x7d, 0x6d,
    0x85, 0xb0, 0x8e, 0x95, 0x1f, 0x22, 0x0d, 0xdf,
    0x2a, 0x78, 0xd5, 0x73, 0x1c, 0xb4, 0x40, 0xa1,
    0xb9, 0x3c, 0xca, 0x58, 0x92, 0x34, 0xcc, 0xce,
    0xd7, 0x42, 0x90, 0x0f, 0x8b, 0x7f, 0x32, 0xed,
    0x5c, 0x9d, 0xc8, 0x99, 0xad, 0x4e, 0x56, 0xa6,
    0xf7, 0x68, 0xb7, 0x25, 0x82, 0x37, 0x3a, 0x51,
    0x69, 0x26, 0x38, 0x52, 0x9e, 0x9a, 0x4f, 0xa7,
    0x43, 0x10, 0x80, 0xee, 0x3d, 0x59, 0x35, 0xcf,
    0x79, 0x74, 0xb5, 0xa2, 0xb1, 0x96, 0x23, 0xe0,
    0xbe, 0x05, 0xf5, 0x6e, 0x19, 0xc5, 0x66, 0x49,
    0xf0, 0xd1, 0x54, 0xa9, 0x70, 0x4b, 0xa4, 0xe2,
    0xe6, 0xe5, 0xab, 0xe4, 0xd2, 0xaa, 0x4c, 0xe3,
    0x06, 0x6f, 0xc6, 0x4a, 0x75, 0xa3, 0x97, 0xe1,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// Texture pattern data from ScummVM (vectorPatternTextures).
/// Boolean array indexed by offset from PATTERN_TEXTURE_OFFSET.
const PATTERN_TEXTURES: [bool; 256] = [
     true, true,false,false,false,false, true, true, true, true,false,false,false,false, true, true,
    false,false,false,false,false,false,false,false, true, true, true, true, true, true, true, true,
     true, true, true, true,false,false, true, true,false,false,false,false, true, true,false,false,
    false,false,false,false,false,false,false,false, true, true, true, true, true, true, true, true,
    false,false, true, true, true, true,false,false, true, true,false,false, true, true,false,false,
    false,false,false,false,false,false,false,false, true, true, true, true, true, true, true, true,
    false,false, true, true, true, true,false,false,false,false, true, true,false,false, true, true,
    false,false,false,false,false,false,false,false, true, true, true, true, true, true, true, true,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
    false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,false,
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
    let mut pattern_texture = 0u8;
    if state.pattern_use_texture() {
        pattern_texture = reader.read_byte()?;
    }
    let (mut x, mut y) = reader.read_abs_coords()?;
    draw_pattern(screens, state, x, y, pattern_texture);

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        if state.pattern_use_texture() {
            pattern_texture = reader.read_byte()?;
        }
        let (x2, y2) = reader.read_rel_coords(x, y)?;
        draw_pattern(screens, state, x2, y2, pattern_texture);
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
    let mut pattern_texture = 0u8;
    if state.pattern_use_texture() {
        pattern_texture = reader.read_byte()?;
    }
    let (mut x, mut y) = reader.read_abs_coords()?;
    draw_pattern(screens, state, x, y, pattern_texture);

    while let Some(b) = reader.peek_byte() {
        if b >= 0xF0 {
            break;
        }
        if state.pattern_use_texture() {
            pattern_texture = reader.read_byte()?;
        }
        let (x2, y2) = reader.read_medium_coords(x, y)?;
        draw_pattern(screens, state, x2, y2, pattern_texture);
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
        let mut pattern_texture = 0u8;
        if state.pattern_use_texture() {
            pattern_texture = reader.read_byte()?;
        }
        let (x, y) = reader.read_abs_coords()?;
        draw_pattern(screens, state, x, y, pattern_texture);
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
            // Embedded view (CEL): 3 bytes padding + 2 bytes size + cel data
            // ScummVM reads: vectorGetAbsCoordsNoMirror (3 bytes), then u16 LE size
            // But in the reordered PIC, the 3 bytes after OPX 0x01 are padding (0,0,0),
            // not coordinates. The actual display position comes from the cel header.
            let _pad1 = reader.read_byte()?;
            let _pad2 = reader.read_byte()?;
            let _pad3 = reader.read_byte()?;
            let size_lo = reader.read_byte()? as usize;
            let size_hi = reader.read_byte()? as usize;
            let size = size_lo | (size_hi << 8);
            let cel_start = reader.pos;
            draw_embedded_cel(reader.data, cel_start, size, screens);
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

/// Scanline-based flood fill matching ScummVM's vectorFloodFill.
///
/// The boundary screen depends on which screens are enabled:
/// - Visual enabled: match against visual screen (white = unfilled)
/// - Priority only: match against priority screen (0 = unfilled)
/// - Control only: match against control screen (0 = unfilled)
///
/// All enabled screens are written to, but only one screen is used for
/// boundary detection.
fn flood_fill(screens: &mut PicScreens, state: &DrawState, start_x: i32, start_y: i32) {
    if start_x < 0
        || start_y < 0
        || start_x >= screens.width as i32
        || start_y >= screens.height as i32
    {
        return;
    }

    let w = screens.width as i32;
    let h = screens.height as i32;
    let wu = screens.width;
    let start_idx = start_y as usize * wu + start_x as usize;

    let color_white: u8 = if state.is_ega { 15 } else { 0xFF };

    // Determine which screen to use for fill-match boundary detection,
    // and check abort conditions (taken directly from Sierra SCI via ScummVM).
    #[derive(Clone, Copy)]
    enum MatchScreen { Visual, Priority, Control }

    let (match_screen, search_color) = if state.visual_enabled {
        // Abort if fill color is white, or start pixel isn't white
        let search = screens.visual[start_idx];
        let search = if state.is_ega {
            // EGA: extract visible color from dithered byte
            if (start_x ^ start_y) & 1 != 0 {
                (search ^ (search >> 4)) & 0x0F
            } else {
                search & 0x0F
            }
        } else {
            search
        };
        if state.visual_color == color_white || search != color_white {
            return;
        }
        (MatchScreen::Visual, search)
    } else if state.priority_enabled {
        // Abort if fill priority is 0, or start pixel's priority isn't 0
        let search = screens.priority[start_idx];
        if state.priority_color == 0 || search != 0 {
            return;
        }
        (MatchScreen::Priority, search)
    } else if state.control_enabled {
        // Abort if fill control is 0, or start pixel's control isn't 0
        let search = screens.control[start_idx];
        if state.control_color == 0 || search != 0 {
            return;
        }
        (MatchScreen::Control, search)
    } else {
        return;
    };

    // Check if a pixel matches the fill-target on the boundary screen
    let is_fill_match = |screens: &PicScreens, x: i32, y: i32| -> bool {
        let idx = y as usize * wu + x as usize;
        match match_screen {
            MatchScreen::Visual => {
                if state.is_ega {
                    let c = screens.visual[idx];
                    let c = if (x ^ y) & 1 != 0 {
                        (c ^ (c >> 4)) & 0x0F
                    } else {
                        c & 0x0F
                    };
                    c == search_color
                } else {
                    screens.visual[idx] == search_color
                }
            }
            MatchScreen::Priority => screens.priority[idx] == search_color,
            MatchScreen::Control => screens.control[idx] == search_color,
        }
    };

    // Write a pixel to all enabled screens
    let put_fill_pixel = |screens: &mut PicScreens, x: i32, y: i32| {
        let idx = y as usize * wu + x as usize;
        if state.visual_enabled {
            if state.is_ega {
                let (c1, c2) = state.ega_dither[state.visual_color as usize];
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
    };

    // Scanline flood fill (matching ScummVM's algorithm)
    let mut stack: Vec<(i32, i32)> = vec![(start_x, start_y)];

    while let Some((px, py)) = stack.pop() {
        if !is_fill_match(screens, px, py) {
            continue;
        }

        // Fill the starting pixel
        put_fill_pixel(screens, px, py);

        // Expand west
        let mut cur_left = px;
        while cur_left > 0 && is_fill_match(screens, cur_left - 1, py) {
            cur_left -= 1;
            put_fill_pixel(screens, cur_left, py);
        }

        // Expand east
        let mut cur_right = px;
        while cur_right < w - 1 && is_fill_match(screens, cur_right + 1, py) {
            cur_right += 1;
            put_fill_pixel(screens, cur_right, py);
        }

        // Check scanline above
        if py > 0 {
            let mut a_set = false;
            for i in cur_left..=cur_right {
                if is_fill_match(screens, i, py - 1) {
                    if !a_set {
                        stack.push((i, py - 1));
                        a_set = true;
                    }
                } else {
                    a_set = false;
                }
            }
        }

        // Check scanline below
        if py < h - 1 {
            let mut b_set = false;
            for i in cur_left..=cur_right {
                if is_fill_match(screens, i, py + 1) {
                    if !b_set {
                        stack.push((i, py + 1));
                        b_set = true;
                    }
                } else {
                    b_set = false;
                }
            }
        }
    }
}

/// Draw a pattern (circle or rectangle) at the given position.
/// Matches ScummVM's vectorPattern() with bounding box: (x-size, y-size) to (x+size+2, y+size+1).
fn draw_pattern(
    screens: &mut PicScreens,
    state: &DrawState,
    cx: i32,
    cy: i32,
    pattern_texture: u8,
) {
    let size = state.pattern_size() as i32;
    let use_texture = state.pattern_use_texture();
    let texture_idx = ((pattern_texture >> 1) & 0x7F) as usize;
    let texture_offset = if texture_idx < PATTERN_TEXTURE_OFFSET.len() {
        PATTERN_TEXTURE_OFFSET[texture_idx] as usize
    } else {
        0
    };

    // Bounding box matching ScummVM: Common::Rect(x - size, y - size, x + size + 2, y + size + 1)
    // Rect is exclusive on right/bottom, so iteration: left..right, top..bottom
    let box_left = cx - size;
    let box_top = cy - size;
    let box_right = cx + size + 2; // exclusive
    let box_bottom = cy + size + 1; // exclusive

    if state.pattern_is_rect() {
        if use_texture {
            let mut texture_pos = texture_offset;
            for y in box_top..box_bottom {
                for x in box_left..box_right {
                    if texture_pos < PATTERN_TEXTURES.len() && PATTERN_TEXTURES[texture_pos] {
                        put_pixel(screens, state, x, y);
                    }
                    texture_pos += 1;
                }
            }
        } else {
            for y in box_top..box_bottom {
                for x in box_left..box_right {
                    put_pixel(screens, state, x, y);
                }
            }
        }
    } else {
        // Circle pattern using bitmap data from ScummVM
        if size as usize >= CIRCLE_BITMAPS.len() {
            return;
        }
        let circle_data = CIRCLE_BITMAPS[size as usize];
        let mut bitmap_byte_idx = 0usize;
        let mut bitmap = if !circle_data.is_empty() {
            circle_data[0]
        } else {
            return;
        };
        let mut bit_no = 0u8;

        if use_texture {
            let mut texture_pos = texture_offset;
            for y in box_top..box_bottom {
                for x in box_left..box_right {
                    if bit_no == 8 {
                        bitmap_byte_idx += 1;
                        if bitmap_byte_idx < circle_data.len() {
                            bitmap = circle_data[bitmap_byte_idx];
                        } else {
                            bitmap = 0;
                        }
                        bit_no = 0;
                    }
                    if bitmap & 1 != 0 {
                        if texture_pos < PATTERN_TEXTURES.len() && PATTERN_TEXTURES[texture_pos] {
                            put_pixel(screens, state, x, y);
                        }
                        texture_pos += 1;
                    }
                    bit_no += 1;
                    bitmap >>= 1;
                }
            }
        } else {
            for y in box_top..box_bottom {
                for x in box_left..box_right {
                    if bit_no == 8 {
                        bitmap_byte_idx += 1;
                        if bitmap_byte_idx < circle_data.len() {
                            bitmap = circle_data[bitmap_byte_idx];
                        } else {
                            bitmap = 0;
                        }
                        bit_no = 0;
                    }
                    if bitmap & 1 != 0 {
                        put_pixel(screens, state, x, y);
                    }
                    bit_no += 1;
                    bitmap >>= 1;
                }
            }
        }
    }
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
/// VGA RLE control byte format (matches ScummVM's unpackCelData for kViewVga):
///   0x00-0x3F: literal copy, length = control & 0x3F
///   0x40-0x7F: literal copy, length = (control & 0x3F) + 64
///   0x80-0xBF: fill with next byte, length = control & 0x3F
///   0xC0-0xFF: skip (clear color), length = control & 0x3F
fn draw_embedded_cel(
    data: &[u8],
    cel_start: usize,
    size: usize,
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

        let run_length = match control & 0xC0 {
            0x00 => (control & 0x3F) as usize,
            0x40 => (control & 0x3F) as usize + 64,
            0x80 => (control & 0x3F) as usize,
            0xC0 => (control & 0x3F) as usize,
            _ => unreachable!(),
        };

        match control & 0xC0 {
            0x00 | 0x40 => {
                // Literal copy from rle stream
                let count = run_length.min(total_pixels - pix_pos);
                for _ in 0..count {
                    if rle_pos >= rle_data.len() {
                        break;
                    }
                    pixels[pix_pos] = rle_data[rle_pos];
                    rle_pos += 1;
                    pix_pos += 1;
                }
            }
            0x80 => {
                // Fill with next byte
                if rle_pos >= rle_data.len() {
                    break;
                }
                let fill_byte = rle_data[rle_pos];
                rle_pos += 1;
                let count = run_length.min(total_pixels - pix_pos);
                for _ in 0..count {
                    pixels[pix_pos] = fill_byte;
                    pix_pos += 1;
                }
            }
            0xC0 => {
                // Skip pixels (already filled with clear_color)
                pix_pos += run_length.min(total_pixels - pix_pos);
            }
            _ => unreachable!(),
        }
    }

    // Blit the decoded pixels onto the visual screen at (0, 0)
    for row in 0..height {
        for col in 0..width {
            let px = col;
            let py = row;

            let src_idx = row * width + col;
            let color = pixels[src_idx];

            if color == clear_color {
                continue;
            }

            if px < screens.width && py < screens.height {
                let dst_idx = py * screens.width + px;
                screens.visual[dst_idx] = color;
            }
        }
    }
}
