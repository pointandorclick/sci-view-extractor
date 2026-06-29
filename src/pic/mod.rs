pub mod reorder;
pub mod sci11;
pub mod sci32;
pub mod vector;

use crate::error::SciError;
use crate::palette;
use crate::resource::SciVersion;

/// The three rendered screens from a PIC resource.
pub struct PicScreens {
    /// Visual screen - palette indices (320x190 for SCI0, 320x200 for SCI1+).
    pub visual: Vec<u8>,
    /// Priority screen - values 0-15.
    pub priority: Vec<u8>,
    /// Control screen - values 0-15.
    pub control: Vec<u8>,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// RGB palette (256 * 3 bytes).
    pub palette: [u8; 768],
    /// Whether priority/control screens contain meaningful data.
    /// SCI32 PICs are purely bitmap-based and don't have separate priority/control maps.
    pub has_priority_control: bool,
}

impl PicScreens {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            visual: vec![0xFF; width * height], // 0xFF = white (default background)
            priority: vec![0; width * height],
            control: vec![0; width * height],
            width,
            height,
            palette: [0; 768],
            has_priority_control: true,
        }
    }
}

/// Decode a PIC resource into three screens.
pub fn decode_pic(
    data: &[u8],
    version: SciVersion,
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    match version {
        SciVersion::Sci0 => decode_sci0_pic(data, game_palette),
        SciVersion::Sci1 => decode_sci1_pic(data, game_palette),
        SciVersion::Sci11 => decode_sci11_pic(data, game_palette),
        SciVersion::Sci32 => sci32::decode_sci32_pic(data, game_palette),
    }
}

/// Decode an SCI0/SCI01 PIC - pure vector drawing.
/// SCI01 games (like LSL1VGA) use SCI0 resource format but VGA graphics.
/// We detect this by checking if the data starts with OPX 0x02 (VGA palette set).
/// PICs compressed with method 4 (LZW + pic reorder) need reordering first.
fn decode_sci0_pic(
    data: &[u8],
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    // Check if data needs pic reordering (method 4 LZW output that hasn't been reordered)
    // Reordered data starts with 0xFE, raw LZW output does not.
    let data = if data.len() > 13 && data[0] != 0xFE && data[0] != 0xF0 && data[0] != 0xF2 {
        // Try to reorder - if it fails, use the data as-is
        match reorder::reorder_pic(data) {
            Ok(reordered) => reordered,
            Err(_) => data.to_vec(),
        }
    } else {
        data.to_vec()
    };

    // Detect if this is actually an SCI01 VGA pic
    // SCI01 VGA PICs start with 0xFE 0x02 (OPX SET_PALETTE)
    let is_vga = data.len() >= 2 && data[0] == 0xFE && data[1] == 0x02;

    let mut screens = PicScreens::new(320, 190);

    if is_vga {
        if let Some(pal) = game_palette {
            screens.palette = *pal;
        }
        let mut state = vector::DrawState::new_vga();
        vector::draw_vector_data(&data, &mut screens, &mut state)?;
    } else {
        screens.palette = palette::default_ega_palette();
        let mut state = vector::DrawState::new_ega();
        vector::draw_vector_data(&data, &mut screens, &mut state)?;
    }

    Ok(screens)
}

/// Decode an SCI1 (VGA) PIC - vector drawing with reordering.
/// Some SCI1 games (e.g., qfg1vga) have PICs in SCI1.1 format (0x26 header).
fn decode_sci1_pic(
    data: &[u8],
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    // Check if this PIC is actually in SCI1.1 format
    if data.len() >= 2 {
        let header_size = u16::from_le_bytes([data[0], data[1]]) as usize;
        if header_size == 0x26 || header_size == 0x0E {
            return sci11::decode_sci11_pic(data, game_palette);
        }
    }

    let mut screens = PicScreens::new(320, 190);

    if let Some(pal) = game_palette {
        screens.palette = *pal;
    }

    // SCI1 PICs need reordering after decompression
    let reordered = reorder::reorder_pic(data)?;

    let mut state = vector::DrawState::new_vga();
    vector::draw_vector_data(&reordered, &mut screens, &mut state)?;

    Ok(screens)
}

/// Decode an SCI1.1 (VGA) PIC - bitmap visual + vector priority/control.
fn decode_sci11_pic(
    data: &[u8],
    game_palette: Option<&[u8; 768]>,
) -> Result<PicScreens, SciError> {
    sci11::decode_sci11_pic(data, game_palette)
}
