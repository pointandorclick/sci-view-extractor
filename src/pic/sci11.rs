use crate::error::SciError;
use crate::palette;
use crate::pic::vector;
use crate::pic::PicScreens;

/// Decode an SCI1.1 PIC resource.
///
/// SCI1.1 PICs have a 0x26-byte header followed by priority band data,
/// then CEL bitmap data (visual screen), vector data (priority/control),
/// and palette data.
pub fn decode_sci11_pic(
    data: &[u8],
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    if data.len() < 4 {
        return Err(SciError::InvalidPic("SCI1.1 PIC data too small".into()));
    }

    let header_size = u16::from_le_bytes([data[0], data[1]]) as usize;

    if header_size != 0x26 && header_size != 0x0E {
        if header_size == 0 || header_size > data.len() {
            return Err(SciError::InvalidPic(format!(
                "Invalid SCI1.1 header size: {:#06x}",
                header_size
            )));
        }
    }

    if data.len() < header_size {
        return Err(SciError::InvalidPic(
            "SCI1.1 PIC data shorter than header".into(),
        ));
    }

    let mut screens = PicScreens::new(320, 200);

    if let Some(pal) = game_palette {
        screens.palette = *pal;
    }

    if header_size == 0x26 {
        decode_standard_sci11(data, &mut screens)?;
    } else if header_size == 0x0E {
        let vector_data = &data[0x0E..];
        let mut state = vector::DrawState::new_vga();
        vector::draw_vector_data(vector_data, &mut screens, &mut state)?;
    } else {
        let vector_data = &data[header_size..];
        let mut state = vector::DrawState::new_vga();
        vector::draw_vector_data(vector_data, &mut screens, &mut state)?;
    }

    Ok(screens)
}

/// Decode a standard SCI1.1 PIC with 0x26 (38-byte) header.
///
/// Header layout (from ScummVM):
///   [0-1]:   header size (0x26)
///   [3]:     priority band count (typically 14)
///   [4]:     has_cel flag
///   [16-19]: vector data offset (u32 LE)
///   [28-31]: palette data offset (u32 LE)
///   [32-35]: CEL header offset (u32 LE)
///   [40+]:   priority band data (priorityBandCount * 2 bytes)
fn decode_standard_sci11(data: &[u8], screens: &mut PicScreens) -> Result<(), SciError> {
    if data.len() < 36 {
        return Err(SciError::InvalidPic("SCI1.1 header too short".into()));
    }

    let has_cel = data[4] != 0;
    let vector_offset = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as usize;
    let palette_offset = u32::from_le_bytes([data[28], data[29], data[30], data[31]]) as usize;
    let cel_header_offset = u32::from_le_bytes([data[32], data[33], data[34], data[35]]) as usize;

    // Parse embedded palette if present
    if palette_offset > 0 && palette_offset < data.len() {
        if let Ok(pal) = palette::parse_embedded_palette(&data[palette_offset..]) {
            screens.palette = pal;
        }
    }

    // Decode CEL bitmap (visual screen)
    if has_cel && cel_header_offset > 0 && cel_header_offset < data.len() {
        decode_cel_bitmap(data, cel_header_offset, screens)?;
    }

    // Draw priority/control from vector data
    if vector_offset > 0 && vector_offset < data.len() {
        let vector_size = data.len() - vector_offset;
        let vector_data = &data[vector_offset..vector_offset + vector_size];
        let mut state = vector::DrawState::new_vga();
        // Disable visual drawing - the CEL bitmap provides the visual
        state.visual_enabled = false;
        vector::draw_vector_data(vector_data, screens, &mut state)?;
    }

    Ok(())
}

/// Decode a CEL bitmap from within a SCI1.1 PIC.
///
/// CEL header (at cel_header_offset):
///   [0-1]:   width (u16 LE)
///   [2-3]:   height (u16 LE)
///   [4]:     displacement x
///   [5]:     displacement y
///   [6]:     clear color (transparent)
///   [24-27]: RLE data offset (u32 LE, from start of PIC data)
///   [28-31]: literal data offset (u32 LE, from start of PIC data)
fn decode_cel_bitmap(
    data: &[u8],
    cel_offset: usize,
    screens: &mut PicScreens,
) -> Result<(), SciError> {
    if cel_offset + 32 > data.len() {
        return Err(SciError::InvalidPic("CEL header extends past data".into()));
    }

    let cel_data = &data[cel_offset..];
    let cel_width = u16::from_le_bytes([cel_data[0], cel_data[1]]) as usize;
    let cel_height = u16::from_le_bytes([cel_data[2], cel_data[3]]) as usize;
    let disp_x = cel_data[4] as usize;
    let disp_y = cel_data[5] as usize;
    let clear_color = cel_data[6];

    let rle_offset = u32::from_le_bytes([cel_data[24], cel_data[25], cel_data[26], cel_data[27]]) as usize;
    let literal_offset = u32::from_le_bytes([cel_data[28], cel_data[29], cel_data[30], cel_data[31]]) as usize;

    if cel_width == 0 || cel_height == 0 {
        return Ok(());
    }

    // Decompress CEL into a temporary buffer
    let mut bitmap = vec![clear_color; cel_width * cel_height];

    if rle_offset > 0 && rle_offset < data.len() {
        unpack_cel_data(data, rle_offset, literal_offset, &mut bitmap)?;
    }

    // Blit the bitmap onto the visual screen
    for row in 0..cel_height {
        for col in 0..cel_width {
            let color = bitmap[row * cel_width + col];
            let dst_x = disp_x + col;
            let dst_y = disp_y + row;

            if dst_x < screens.width && dst_y < screens.height {
                let dst_idx = dst_y * screens.width + dst_x;
                screens.visual[dst_idx] = color;
            }
        }
    }

    Ok(())
}

/// Unpack CEL data using two-stream RLE decompression.
///
/// The RLE stream contains control bytes, the literal stream contains pixel values.
/// Control byte format (top 2 bits):
///   0b00_xxxxxx: copy N literal bytes from literal stream
///   0b01_xxxxxx: copy N+64 literal bytes from literal stream
///   0b10_xxxxxx: fill N pixels with next byte from literal stream
///   0b11_xxxxxx: skip N pixels (leave as clear color)
fn unpack_cel_data(
    data: &[u8],
    rle_offset: usize,
    literal_offset: usize,
    bitmap: &mut [u8],
) -> Result<(), SciError> {
    let mut rle_pos = rle_offset;
    let mut lit_pos = literal_offset;
    let mut pixel_nr = 0usize;
    let total_pixels = bitmap.len();

    while pixel_nr < total_pixels {
        if rle_pos >= data.len() {
            break;
        }

        let control = data[rle_pos];
        rle_pos += 1;

        let op = control >> 6;
        let mut count = (control & 0x3F) as usize;

        match op {
            0b00 => {
                for _ in 0..count {
                    if pixel_nr >= total_pixels || lit_pos >= data.len() {
                        break;
                    }
                    bitmap[pixel_nr] = data[lit_pos];
                    lit_pos += 1;
                    pixel_nr += 1;
                }
            }
            0b01 => {
                count += 64;
                for _ in 0..count {
                    if pixel_nr >= total_pixels || lit_pos >= data.len() {
                        break;
                    }
                    bitmap[pixel_nr] = data[lit_pos];
                    lit_pos += 1;
                    pixel_nr += 1;
                }
            }
            0b10 => {
                if lit_pos >= data.len() {
                    break;
                }
                let color = data[lit_pos];
                lit_pos += 1;
                for _ in 0..count {
                    if pixel_nr >= total_pixels {
                        break;
                    }
                    bitmap[pixel_nr] = color;
                    pixel_nr += 1;
                }
            }
            0b11 => {
                pixel_nr += count;
            }
            _ => unreachable!(),
        }
    }

    Ok(())
}
