use crate::error::SciError;
use crate::palette;
use crate::pic::PicScreens;

const CEL_COMPRESSION_NONE: u8 = 0;
const CEL_COMPRESSION_RLE: u8 = 138;

/// Decode a SCI32 PIC resource into screens.
///
/// SCI32 PICs are purely bitmap-based (no vector drawing). The resource contains:
///   PIC header:
///     [0-1]: header size / offset to first cel header (uint16 LE)
///     [2]:   cel count (uint8)
///     [4-5]: cel header entry size (uint16 LE)
///     [6-9]: hunk palette offset (uint32 LE), 0 if none
///     [10-11]: resolution flag 1 (uint16 LE)
///     [12-13]: resolution flag 2 (uint16 LE)
///
///   Then cel headers starting at offset [0-1], each [4-5] bytes apart.
pub fn decode_sci32_pic(
    data: &[u8],
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    if data.len() < 14 {
        return Err(SciError::InvalidPic("SCI32 PIC data too small".into()));
    }

    let header_size = u16::from_le_bytes([data[0], data[1]]) as usize;
    let cel_count = data[2] as usize;
    let cel_header_size = u16::from_le_bytes([data[4], data[5]]) as usize;
    let palette_offset = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;

    // Resolution detection from PIC header
    let size_flag1 = u16::from_le_bytes([data[10], data[11]]);
    let size_flag2 = u16::from_le_bytes([data[12], data[13]]);

    let (x_res, y_res) = if size_flag2 != 0 {
        (size_flag1 as usize, size_flag2 as usize)
    } else {
        match size_flag1 {
            0 => (320, 200),
            1 => (640, 480),
            2 => (640, 400),
            _ => (320, 200),
        }
    };

    if cel_count == 0 {
        return Err(SciError::InvalidPic("SCI32 PIC has 0 cels".into()));
    }

    let mut screens = PicScreens::new(x_res, y_res);
    // SCI32 PICs are purely bitmap-based; no separate priority/control maps.
    screens.has_priority_control = false;

    // Load palette
    if let Some(pal) = game_palette {
        screens.palette = *pal;
    }

    // Parse embedded hunk palette if present
    if palette_offset > 0 && palette_offset < data.len() {
        if let Ok(pal) = palette::parse_palette_resource(&data[palette_offset..]) {
            screens.palette = pal;
        }
    }

    // Decode each cel and composite onto the visual screen
    for cel_no in 0..cel_count {
        let cel_offset = header_size + cel_header_size * cel_no;
        if cel_offset + 42 > data.len() {
            break;
        }

        decode_sci32_cel(data, cel_offset, &mut screens)?;
    }

    Ok(screens)
}

/// Decode a single SCI32 cel and blit it onto the screens.
///
/// Cel header layout:
///   [0-1]:   width (uint16 LE)
///   [2-3]:   height (uint16 LE)
///   [4-5]:   origin x (int16 LE)
///   [6-7]:   origin y (int16 LE)
///   [8]:     skip color (transparent)
///   [9]:     compression type (0=none, 138=RLE)
///   [10-11]: flags
///   [24-27]: pixel data offset (uint32 LE, from start of resource)
///   [28-31]: uncompressed/literal data offset (uint32 LE)
///   [32-35]: control table offset (uint32 LE)
///   [36-37]: priority (int16 LE)
///   [38-39]: relative position x (int16 LE)
///   [40-41]: relative position y (int16 LE)
fn decode_sci32_cel(
    data: &[u8],
    cel_offset: usize,
    screens: &mut PicScreens,
) -> Result<(), SciError> {
    let h = &data[cel_offset..];

    let width = u16::from_le_bytes([h[0], h[1]]) as usize;
    let height = u16::from_le_bytes([h[2], h[3]]) as usize;
    let _origin_x = i16::from_le_bytes([h[4], h[5]]);
    let _origin_y = i16::from_le_bytes([h[6], h[7]]);
    let skip_color = h[8];
    let compression = h[9];
    let _flags = u16::from_le_bytes([h[10], h[11]]);
    let pixel_offset = u32::from_le_bytes([h[24], h[25], h[26], h[27]]) as usize;
    let literal_offset = u32::from_le_bytes([h[28], h[29], h[30], h[31]]) as usize;
    let control_offset = u32::from_le_bytes([h[32], h[33], h[34], h[35]]) as usize;
    let _priority = i16::from_le_bytes([h[36], h[37]]);
    let rel_x = i16::from_le_bytes([h[38], h[39]]) as isize;
    let rel_y = i16::from_le_bytes([h[40], h[41]]) as isize;

    if width == 0 || height == 0 {
        return Ok(());
    }

    let mut bitmap = vec![skip_color; width * height];

    match compression {
        CEL_COMPRESSION_NONE => {
            // Uncompressed: raw pixel data at pixel_offset
            if pixel_offset < data.len() {
                let available = data.len() - pixel_offset;
                let needed = width * height;
                let copy_len = available.min(needed);
                bitmap[..copy_len].copy_from_slice(&data[pixel_offset..pixel_offset + copy_len]);
            }
        }
        CEL_COMPRESSION_RLE => {
            decode_rle_cel(data, width, height, skip_color, pixel_offset, literal_offset, control_offset, &mut bitmap)?;
        }
        _ => {
            return Err(SciError::InvalidPic(format!(
                "Unknown SCI32 cel compression type: {}",
                compression
            )));
        }
    }

    // Blit onto the visual screen
    for row in 0..height {
        for col in 0..width {
            let color = bitmap[row * width + col];
            if color == skip_color {
                continue;
            }

            let dst_x = rel_x + col as isize;
            let dst_y = rel_y + row as isize;

            if dst_x >= 0
                && dst_y >= 0
                && (dst_x as usize) < screens.width
                && (dst_y as usize) < screens.height
            {
                let dst_idx = dst_y as usize * screens.width + dst_x as usize;
                screens.visual[dst_idx] = color;
            }
        }
    }

    Ok(())
}

/// Decode SCI32 RLE-compressed cel data.
///
/// The control table at `control_offset` contains per-row offsets:
///   - First `height` uint32s: offsets into the RLE control stream (relative to pixel_offset)
///   - Next `height` uint32s: offsets into the literal data stream (relative to literal_offset)
///
/// RLE control byte format:
///   bit 7 set (0x80+): run-length encoded
///     bit 6 also set (0xC0+): fill with skip color, length = byte & 0x3F
///     bit 6 clear (0x80-0xBF): fill with next literal byte, length = byte & 0x3F
///   bit 7 clear (0x00-0x7F): copy `byte` literal bytes from literal stream
fn decode_rle_cel(
    data: &[u8],
    width: usize,
    height: usize,
    skip_color: u8,
    pixel_offset: usize,
    literal_offset: usize,
    control_offset: usize,
    bitmap: &mut [u8],
) -> Result<(), SciError> {
    for y in 0..height {
        let ctrl_entry = control_offset + y * 4;
        if ctrl_entry + 4 > data.len() {
            break;
        }
        let row_rle_offset = u32::from_le_bytes([
            data[ctrl_entry],
            data[ctrl_entry + 1],
            data[ctrl_entry + 2],
            data[ctrl_entry + 3],
        ]) as usize;

        let lit_entry = control_offset + height * 4 + y * 4;
        if lit_entry + 4 > data.len() {
            break;
        }
        let row_lit_offset = u32::from_le_bytes([
            data[lit_entry],
            data[lit_entry + 1],
            data[lit_entry + 2],
            data[lit_entry + 3],
        ]) as usize;

        let mut rle_pos = pixel_offset + row_rle_offset;
        let mut lit_pos = literal_offset + row_lit_offset;
        let row_start = y * width;
        let mut x = 0usize;

        while x < width {
            if rle_pos >= data.len() {
                break;
            }

            let control = data[rle_pos];
            rle_pos += 1;
            let length = (control & 0x3F) as usize;

            if control & 0x80 != 0 {
                // Run-length encoded
                if control & 0x40 != 0 {
                    // Fill with skip color
                    for _ in 0..length {
                        if x >= width {
                            break;
                        }
                        bitmap[row_start + x] = skip_color;
                        x += 1;
                    }
                } else {
                    // Fill with next literal byte
                    if lit_pos >= data.len() {
                        break;
                    }
                    let fill_color = data[lit_pos];
                    lit_pos += 1;
                    for _ in 0..length {
                        if x >= width {
                            break;
                        }
                        bitmap[row_start + x] = fill_color;
                        x += 1;
                    }
                }
            } else {
                // Uncompressed literal run
                for _ in 0..length {
                    if x >= width || lit_pos >= data.len() {
                        break;
                    }
                    bitmap[row_start + x] = data[lit_pos];
                    lit_pos += 1;
                    x += 1;
                }
            }
        }
    }

    Ok(())
}
