use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use crate::error::SciError;
use crate::palette::MASK_PALETTE;
use crate::pic::PicScreens;

/// Export all three screens from a PIC as PNG files.
/// If `pad` is true and the image height is 190, pad to 200 by adding 10 black rows at the top.
/// If `remap_priority` is true, remap priority values to sequential walk-behind numbers (1, 2, 3, ...)
/// so they map directly to AGS walk-behind areas.
pub fn export_pic(
    screens: &PicScreens,
    output_dir: &Path,
    pic_number: u16,
    pad: bool,
    remap_priority: bool,
) -> Result<(), SciError> {
    fs::create_dir_all(output_dir).map_err(|e| SciError::Io(e))?;

    let visual_path = output_dir.join(format!("pic_{:03}_visual.png", pic_number));
    let priority_path = output_dir.join(format!("pic_{:03}_priority.png", pic_number));
    let control_path = output_dir.join(format!("pic_{:03}_control.png", pic_number));

    let pad_rows = if pad && screens.height == 190 { 10 } else { 0 };

    export_visual_png(screens, &visual_path, pad_rows)?;

    if screens.has_priority_control {
        let priority_data = if remap_priority {
            remap_priority_to_walkbehinds(&screens.priority)
        } else {
            screens.priority.clone()
        };
        export_mask_png(&priority_data, screens.width, screens.height, &priority_path, pad_rows)?;
        export_mask_png(&screens.control, screens.width, screens.height, &control_path, pad_rows)?;
    }

    Ok(())
}

/// Remap priority values to sequential walk-behind numbers.
/// Finds all unique non-zero priority values, sorts them, and maps them to 1, 2, 3, ...
/// so they correspond directly to AGS walk-behind area numbers.
/// Priority 0 (no area) is preserved as 0.
fn remap_priority_to_walkbehinds(priority: &[u8]) -> Vec<u8> {
    // Collect unique non-zero priority values
    let mut seen = [false; 16];
    for &p in priority {
        seen[p as usize] = true;
    }

    // Build mapping: original priority value -> sequential walk-behind number
    let mut mapping = [0u8; 16];
    let mut next_wb = 1u8;
    for i in 1..16 {
        if seen[i] {
            mapping[i] = next_wb;
            next_wb += 1;
        }
    }

    // Apply mapping
    priority.iter().map(|&p| mapping[p as usize]).collect()
}

/// Export the visual screen as a 24-bit RGB PNG.
fn export_visual_png(screens: &PicScreens, path: &Path, pad_rows: usize) -> Result<(), SciError> {
    let file = File::create(path).map_err(SciError::Io)?;
    let w = BufWriter::new(file);

    let out_height = screens.height + pad_rows;
    let mut encoder = png::Encoder::new(w, screens.width as u32, out_height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);

    let mut writer = encoder
        .write_header()
        .map_err(|e| SciError::PngError(e.to_string()))?;

    // Convert palette-indexed pixels to RGB
    let mut rgb_data = Vec::with_capacity(screens.width * screens.height * 3);
    for &pixel in &screens.visual {
        let idx = pixel as usize;
        let r = screens.palette[idx * 3];
        let g = screens.palette[idx * 3 + 1];
        let b = screens.palette[idx * 3 + 2];
        rgb_data.push(r);
        rgb_data.push(g);
        rgb_data.push(b);
    }

    // Prepend black padding rows at the top if needed
    if pad_rows > 0 {
        let pad_bytes = vec![0u8; screens.width * pad_rows * 3];
        let mut padded = pad_bytes;
        padded.extend_from_slice(&rgb_data);
        rgb_data = padded;
    }

    writer
        .write_image_data(&rgb_data)
        .map_err(|e| SciError::PngError(e.to_string()))?;

    Ok(())
}

/// Export a mask screen (priority or control) as an 8-bit indexed PNG.
/// The palette uses distinct visible colors so the mask is human-readable,
/// while the palette indices (0-15) are the actual meaningful values for AGS import.
fn export_mask_png(
    mask_data: &[u8],
    width: usize,
    height: usize,
    path: &Path,
    pad_rows: usize,
) -> Result<(), SciError> {
    let file = File::create(path).map_err(SciError::Io)?;
    let w = BufWriter::new(file);

    let out_height = height + pad_rows;
    let mut encoder = png::Encoder::new(w, width as u32, out_height as u32);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);

    // Set the palette (16 colors * 3 = 48 bytes)
    encoder.set_palette(MASK_PALETTE.to_vec());

    let mut writer = encoder
        .write_header()
        .map_err(|e| SciError::PngError(e.to_string()))?;

    // Prepend black (index 0) padding rows, then the actual mask data
    if pad_rows > 0 {
        let mut padded = Vec::with_capacity(width * out_height);
        padded.resize(width * pad_rows, 0); // index 0 = black
        padded.extend_from_slice(mask_data);
        writer
            .write_image_data(&padded)
            .map_err(|e| SciError::PngError(e.to_string()))?;
    } else {
        writer
            .write_image_data(mask_data)
            .map_err(|e| SciError::PngError(e.to_string()))?;
    }

    Ok(())
}
