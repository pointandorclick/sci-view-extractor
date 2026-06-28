use crate::error::SciError;

/// Standard EGA 16-color palette (RGB triplets).
pub const EGA_PALETTE: [u8; 48] = [
    0x00, 0x00, 0x00, // 0: Black
    0x00, 0x00, 0xAA, // 1: Blue
    0x00, 0xAA, 0x00, // 2: Green
    0x00, 0xAA, 0xAA, // 3: Cyan
    0xAA, 0x00, 0x00, // 4: Red
    0xAA, 0x00, 0xAA, // 5: Magenta
    0xAA, 0x55, 0x00, // 6: Brown
    0xAA, 0xAA, 0xAA, // 7: Light Gray
    0x55, 0x55, 0x55, // 8: Dark Gray
    0x55, 0x55, 0xFF, // 9: Light Blue
    0x55, 0xFF, 0x55, // 10: Light Green
    0x55, 0xFF, 0xFF, // 11: Light Cyan
    0xFF, 0x55, 0x55, // 12: Light Red
    0xFF, 0x55, 0xFF, // 13: Light Magenta
    0xFF, 0xFF, 0x55, // 14: Yellow
    0xFF, 0xFF, 0xFF, // 15: White
];

/// Default EGA dither palette mapping.
pub const EGA_DITHER_DEFAULT: [(u8, u8); 256] = {
    let mut table = [(0u8, 0u8); 256];
    let mut i = 0;
    while i < 256 {
        table[i] = (i as u8, i as u8);
        i += 1;
    }
    table
};

/// Build a full 256-entry RGB palette from the EGA palette.
pub fn default_ega_palette() -> [u8; 768] {
    let mut palette = [0u8; 768];
    palette[..48].copy_from_slice(&EGA_PALETTE);
    palette
}

/// SCI palette format constants (matching ScummVM).
const SCI_PAL_FORMAT_CONSTANT: u8 = 0; // 3 bytes per entry: R, G, B
const SCI_PAL_FORMAT_VARIABLE: u8 = 1; // 4 bytes per entry: used, R, G, B

/// Parse a SCI1/SCI1.1 palette resource.
///
/// Two formats exist (matching ScummVM's createFromData):
/// - SCI0/SCI1: data[0]==0 && data[1]==1 → offset 260, 256 colors, 4 bytes each
/// - SCI1.1: start_color at data[25], count at data[29..31] LE, format at data[32], data at offset 37
pub fn parse_palette_resource(data: &[u8]) -> Result<[u8; 768], SciError> {
    if data.len() < 37 {
        return Err(SciError::InvalidPalette(format!(
            "Palette resource too small: {} bytes",
            data.len()
        )));
    }

    let mut palette = [0u8; 768];

    let is_sci0_sci1 = (data[0] == 0 && data[1] == 1)
        || (data[0] == 0 && data[1] == 0 && data.len() >= 31
            && u16::from_be_bytes([data[29], data[30]]) == 0);

    if is_sci0_sci1 {
        // SCI0/SCI1 palette format
        let pal_offset = 260;
        let color_count = 256usize;
        let pal_format = SCI_PAL_FORMAT_VARIABLE;

        if pal_format == SCI_PAL_FORMAT_VARIABLE {
            if data.len() < pal_offset + 4 * color_count {
                return Err(SciError::InvalidPalette("SCI0/1 palette too small".into()));
            }
            for i in 0..color_count {
                let off = pal_offset + i * 4;
                // used, R, G, B
                let _used = data[off];
                palette[i * 3] = data[off + 1];
                palette[i * 3 + 1] = data[off + 2];
                palette[i * 3 + 2] = data[off + 3];
            }
        }
    } else {
        // SCI1.1 palette format
        let pal_format = data[32];
        let pal_offset = 37usize;
        let color_start = data[25] as usize;
        let color_count = u16::from_le_bytes([data[29], data[30]]) as usize;

        match pal_format {
            SCI_PAL_FORMAT_CONSTANT => {
                // 3 bytes per entry: R, G, B
                for i in 0..color_count {
                    let off = pal_offset + i * 3;
                    if off + 2 >= data.len() {
                        break;
                    }
                    let color_index = color_start + i;
                    if color_index >= 256 {
                        break;
                    }
                    palette[color_index * 3] = data[off];
                    palette[color_index * 3 + 1] = data[off + 1];
                    palette[color_index * 3 + 2] = data[off + 2];
                }
            }
            SCI_PAL_FORMAT_VARIABLE => {
                // 4 bytes per entry: used, R, G, B
                for i in 0..color_count {
                    let off = pal_offset + i * 4;
                    if off + 3 >= data.len() {
                        break;
                    }
                    let color_index = color_start + i;
                    if color_index >= 256 {
                        break;
                    }
                    let _used = data[off];
                    palette[color_index * 3] = data[off + 1];
                    palette[color_index * 3 + 1] = data[off + 2];
                    palette[color_index * 3 + 2] = data[off + 3];
                }
            }
            _ => {
                return Err(SciError::InvalidPalette(format!(
                    "Unknown palette format: {}",
                    pal_format
                )));
            }
        }
    }

    Ok(palette)
}

/// Parse an embedded palette within a PIC resource.
/// Uses the same format as standalone palette resources.
pub fn parse_embedded_palette(data: &[u8]) -> Result<[u8; 768], SciError> {
    parse_palette_resource(data)
}

/// Distinct visible colors for priority/control masks.
/// Index 0 = black (no area), indices 1-15 = distinct colors.
pub const MASK_PALETTE: [u8; 48] = [
    0x00, 0x00, 0x00, // 0: Black (no area)
    0x00, 0x00, 0xFF, // 1: Blue
    0x00, 0xFF, 0x00, // 2: Green
    0x00, 0xFF, 0xFF, // 3: Cyan
    0xFF, 0x00, 0x00, // 4: Red
    0xFF, 0x00, 0xFF, // 5: Magenta
    0xFF, 0xFF, 0x00, // 6: Yellow
    0xFF, 0xFF, 0xFF, // 7: White
    0x80, 0x80, 0x80, // 8: Gray
    0x00, 0x00, 0x80, // 9: Dark Blue
    0x00, 0x80, 0x00, // 10: Dark Green
    0x00, 0x80, 0x80, // 11: Dark Cyan
    0x80, 0x00, 0x00, // 12: Dark Red
    0x80, 0x00, 0x80, // 13: Dark Magenta
    0x80, 0x80, 0x00, // 14: Dark Yellow
    0xC0, 0xC0, 0xC0, // 15: Light Gray
];
