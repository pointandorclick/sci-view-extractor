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
    if data.len() < 14 {
        return Err(SciError::InvalidPalette(format!(
            "Palette resource too small: {} bytes",
            data.len()
        )));
    }

    // Try to detect HunkPalette format (SCI32): byte at offset 10 is the palette
    // count (should be 1), and the data doesn't match SCI0/SCI1 signatures.
    let is_sci0_sci1 = data.len() >= 37
        && ((data[0] == 0 && data[1] == 1)
            || (data[0] == 0 && data[1] == 0 && data.len() >= 31
                && u16::from_be_bytes([data[29], data[30]]) == 0));

    // Check if it could be a HunkPalette: offset 10 should be 1 (one palette),
    // and the SCI0/SCI1/SCI1.1 detection shouldn't match
    if !is_sci0_sci1 && data.len() >= 15 && data[10] == 1 {
        // Try HunkPalette first; fall back to SCI1.1 format on failure
        if let Ok(pal) = parse_hunk_palette(data) {
            return Ok(pal);
        }
    }

    if data.len() < 37 {
        return Err(SciError::InvalidPalette(format!(
            "Palette resource too small: {} bytes",
            data.len()
        )));
    }

    let mut palette = [0u8; 768];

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

/// Parse a SCI32 HunkPalette resource.
///
/// Layout (matching ScummVM's HunkPalette class):
///   [10]:    number of palettes (uint8, always 0 or 1)
///   [13]:    end of header (kHunkPaletteHeaderSize = 13)
///   The palette entry data starts at offset 13 + 2*numPalettes (getPalPointer).
///   For numPalettes=1, that's offset 15.
///
/// Palette entry header (22 bytes, kEntryHeaderSize):
///   [+10]:   start color index (uint16 LE)
///   [+14]:   color count (uint16 LE)
///   [+16]:   default "used" flag (uint8)
///   [+17]:   shared used flag (uint8) — if 1, no per-color used byte
///
/// Color data follows the 22-byte entry header:
///   If shared_used: 3 bytes per color (R, G, B)
///   If !shared_used: 4 bytes per color (used, R, G, B)
pub fn parse_hunk_palette(data: &[u8]) -> Result<[u8; 768], SciError> {
    const HUNK_HEADER_SIZE: usize = 13;
    const ENTRY_HEADER_SIZE: usize = 22;

    if data.len() < HUNK_HEADER_SIZE {
        return Err(SciError::InvalidPalette("HunkPalette too small".into()));
    }

    let num_palettes = data[10];
    if num_palettes == 0 {
        return Err(SciError::InvalidPalette("HunkPalette has 0 palettes".into()));
    }

    // ScummVM's getPalPointer(): _data.subspan(kHunkPaletteHeaderSize + (2 * _numPalettes))
    // The entry data starts directly at this offset — no indirection.
    let entry_start = HUNK_HEADER_SIZE + 2 * (num_palettes as usize);

    if entry_start + ENTRY_HEADER_SIZE > data.len() {
        return Err(SciError::InvalidPalette("HunkPalette entry header truncated".into()));
    }

    let entry = &data[entry_start..];

    let start_color = u16::from_le_bytes([entry[10], entry[11]]) as usize;
    let color_count = u16::from_le_bytes([entry[14], entry[15]]) as usize;
    let _used_flag = entry[16];
    let shared_used = entry[17] != 0;

    let color_data = &entry[ENTRY_HEADER_SIZE..];
    let bytes_per_color: usize = if shared_used { 3 } else { 4 };

    let mut palette = [0u8; 768];

    for i in 0..color_count {
        let off = i * bytes_per_color;
        if off + bytes_per_color > color_data.len() {
            break;
        }

        let color_index = start_color + i;
        if color_index >= 256 {
            break;
        }

        let (r, g, b) = if shared_used {
            (color_data[off], color_data[off + 1], color_data[off + 2])
        } else {
            // used, R, G, B
            (color_data[off + 1], color_data[off + 2], color_data[off + 3])
        };

        palette[color_index * 3] = r;
        palette[color_index * 3 + 1] = g;
        palette[color_index * 3 + 2] = b;
    }

    Ok(palette)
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
