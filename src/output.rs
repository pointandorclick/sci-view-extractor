use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use crate::error::SciError;
use crate::palette::MASK_PALETTE;
use crate::pic::PicScreens;

/// Export all three screens from a PIC as PNG files.
pub fn export_pic(
    screens: &PicScreens,
    output_dir: &Path,
    pic_number: u16,
) -> Result<(), SciError> {
    fs::create_dir_all(output_dir).map_err(|e| SciError::Io(e))?;

    let visual_path = output_dir.join(format!("pic_{:03}_visual.png", pic_number));
    let priority_path = output_dir.join(format!("pic_{:03}_priority.png", pic_number));
    let control_path = output_dir.join(format!("pic_{:03}_control.png", pic_number));

    export_visual_png(screens, &visual_path)?;
    export_mask_png(&screens.priority, screens.width, screens.height, &priority_path)?;
    export_mask_png(&screens.control, screens.width, screens.height, &control_path)?;

    Ok(())
}

/// Export the visual screen as a 24-bit RGB PNG.
fn export_visual_png(screens: &PicScreens, path: &Path) -> Result<(), SciError> {
    let file = File::create(path).map_err(SciError::Io)?;
    let w = BufWriter::new(file);

    let mut encoder = png::Encoder::new(w, screens.width as u32, screens.height as u32);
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
) -> Result<(), SciError> {
    let file = File::create(path).map_err(SciError::Io)?;
    let w = BufWriter::new(file);

    let mut encoder = png::Encoder::new(w, width as u32, height as u32);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);

    // Set the palette (16 colors * 3 = 48 bytes)
    encoder.set_palette(MASK_PALETTE.to_vec());

    let mut writer = encoder
        .write_header()
        .map_err(|e| SciError::PngError(e.to_string()))?;

    // Mask data values are already 0-15, which map directly to palette indices
    writer
        .write_image_data(mask_data)
        .map_err(|e| SciError::PngError(e.to_string()))?;

    Ok(())
}
