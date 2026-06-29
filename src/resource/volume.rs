use std::fs;
use std::path::{Path, PathBuf};

use crate::error::SciError;
use crate::resource::decompress;
use crate::resource::{ResourceEntry, SciVersion};

/// Probe a resource entry's volume header to detect if this is a SCI32 game.
///
/// SCI32 games like GK1 use 0x80-based type bytes in the map (same as SCI1/SCI1.1)
/// but have 13-byte volume headers with 32-bit sizes. We detect this by reading the
/// volume header and checking if the 9-byte (SCI1) interpretation yields a valid
/// compression method. If not, we try the 13-byte (SCI32) interpretation.
pub fn detect_sci32(game_dir: &Path, entry: &ResourceEntry) -> bool {
    let vol_path = match find_volume_file(game_dir, entry.volume) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let file_data = match fs::read(&vol_path) {
        Ok(d) => d,
        Err(_) => return false,
    };
    let offset = entry.offset as usize;

    // Need at least 13 bytes for a SCI32 header
    if offset + 13 > file_data.len() {
        return false;
    }

    let header = &file_data[offset..];

    // SCI1 9-byte header: type(1) + number(2) + packed(2) + unpacked(2) + compression(2)
    let sci1_compression = u16::from_le_bytes([header[7], header[8]]);

    // Valid SCI1 compression methods: 0, 1, 2, 3, 4, 18, 19, 20
    let sci1_valid = matches!(sci1_compression, 0 | 1 | 2 | 3 | 4 | 18 | 19 | 20);

    if sci1_valid {
        return false;
    }

    // SCI32 13-byte header: type(1) + number(2) + packed(4) + unpacked(4) + compression(2)
    let sci32_compression = u16::from_le_bytes([header[11], header[12]]);

    // Valid SCI32 compression methods: 0, 32
    matches!(sci32_compression, 0 | 32)
}

/// Read and decompress a resource from a volume file.
pub fn read_resource(
    game_dir: &Path,
    entry: &ResourceEntry,
    version: SciVersion,
) -> Result<Vec<u8>, SciError> {
    let vol_path = find_volume_file(game_dir, entry.volume)?;
    let file_data = fs::read(&vol_path)?;
    let offset = entry.offset as usize;

    match version {
        SciVersion::Sci0 => read_sci0_resource(&file_data, offset),
        SciVersion::Sci1 | SciVersion::Sci11 => read_sci1_resource(&file_data, offset, version),
        SciVersion::Sci32 => read_sci32_resource(&file_data, offset),
    }
}

/// Read an SCI0 resource with 8-byte header:
/// type_number(2) + packed_size(2) + unpacked_size(2) + compression(2)
fn read_sci0_resource(file_data: &[u8], offset: usize) -> Result<Vec<u8>, SciError> {
    if offset + 8 > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "SCI0 resource offset {:#x} exceeds file size {}",
            offset,
            file_data.len()
        )));
    }

    let header = &file_data[offset..offset + 8];
    let _type_number = u16::from_le_bytes([header[0], header[1]]);
    let packed_size = u16::from_le_bytes([header[2], header[3]]) as usize;
    let unpacked_size = u16::from_le_bytes([header[4], header[5]]) as usize;
    let compression_method = u16::from_le_bytes([header[6], header[7]]);

    let data_start = offset + 8;
    let data_end = data_start + packed_size;

    if data_end > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "SCI0 resource data extends past end of file: {data_end} > {}",
            file_data.len()
        )));
    }

    let compressed_data = &file_data[data_start..data_end];
    decompress::decompress(compressed_data, compression_method, unpacked_size, SciVersion::Sci0)
}

/// Read an SCI1/SCI1.1 resource with 9-byte header:
/// type(1) + number(2) + packed_size(2) + unpacked_size(2) + compression(2)
fn read_sci1_resource(
    file_data: &[u8],
    offset: usize,
    version: SciVersion,
) -> Result<Vec<u8>, SciError> {
    if offset + 9 > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "Resource offset {:#x} exceeds file size {}",
            offset,
            file_data.len()
        )));
    }

    let header = &file_data[offset..offset + 9];
    let _res_type = header[0];
    let _res_number = u16::from_le_bytes([header[1], header[2]]);
    let packed_size_raw = u16::from_le_bytes([header[3], header[4]]) as usize;
    let unpacked_size = u16::from_le_bytes([header[5], header[6]]) as usize;
    let compression_method = u16::from_le_bytes([header[7], header[8]]);

    // SCI1 with methods 0 (none) and 2 (LZW1) stores packed_size including 4 extra bytes.
    // SCI1 with DCL methods (18/19/20) and SCI1.1 store actual packed size.
    let is_dcl = matches!(compression_method, 18 | 19 | 20);
    let packed_size = match version {
        SciVersion::Sci1 if !is_dcl => {
            if packed_size_raw >= 4 {
                packed_size_raw - 4
            } else {
                packed_size_raw
            }
        }
        _ => packed_size_raw,
    };

    let data_start = offset + 9;
    let data_end = data_start + packed_size;

    if data_end > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "Resource data extends past end of file: {data_end} > {}",
            file_data.len()
        )));
    }

    let compressed_data = &file_data[data_start..data_end];
    decompress::decompress(compressed_data, compression_method, unpacked_size, version)
}

/// Read a SCI32 resource with 13-byte header:
/// type(1) + number(2) + packed_size(4) + unpacked_size(4) + compression(2)
fn read_sci32_resource(file_data: &[u8], offset: usize) -> Result<Vec<u8>, SciError> {
    if offset + 13 > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "SCI32 resource offset {:#x} exceeds file size {}",
            offset,
            file_data.len()
        )));
    }

    let header = &file_data[offset..offset + 13];
    let _res_type = header[0];
    let _res_number = u16::from_le_bytes([header[1], header[2]]);
    let packed_size = u32::from_le_bytes([header[3], header[4], header[5], header[6]]) as usize;
    let unpacked_size =
        u32::from_le_bytes([header[7], header[8], header[9], header[10]]) as usize;
    let compression_method = u16::from_le_bytes([header[11], header[12]]);

    let data_start = offset + 13;
    let data_end = data_start + packed_size;

    if data_end > file_data.len() {
        return Err(SciError::InvalidResource(format!(
            "SCI32 resource data extends past end of file: {data_end} > {}",
            file_data.len()
        )));
    }

    let compressed_data = &file_data[data_start..data_end];
    decompress::decompress(compressed_data, compression_method, unpacked_size, SciVersion::Sci32)
}

/// Find the volume file (e.g., resource.000, RESOURCE.001, ressci.000) with case-insensitive matching.
fn find_volume_file(game_dir: &Path, volume_number: u8) -> Result<PathBuf, SciError> {
    let targets = [
        format!("resource.{:03}", volume_number),
        format!("ressci.{:03}", volume_number),
    ];

    for target in &targets {
        // Try exact match first
        let exact = game_dir.join(target);
        if exact.exists() {
            return Ok(exact);
        }
    }

    // Case-insensitive search
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            for target in &targets {
                if name_str.eq_ignore_ascii_case(target) {
                    return Ok(entry.path());
                }
            }
        }
    }

    // Also check subdirectories (some games like LB2 have files in a GAME/ subdir)
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let subdir = entry.path();
                if let Ok(sub_entries) = fs::read_dir(&subdir) {
                    for sub_entry in sub_entries.flatten() {
                        let name = sub_entry.file_name();
                        let name_str = name.to_string_lossy();
                        for target in &targets {
                            if name_str.eq_ignore_ascii_case(target) {
                                return Ok(sub_entry.path());
                            }
                        }
                    }
                }
            }
        }
    }

    Err(SciError::InvalidResource(format!(
        "Volume file {} not found in {}",
        targets[0],
        game_dir.display()
    )))
}

/// Find the resource.map file with case-insensitive matching.
/// Also checks for resmap.000 (SCI32 naming convention).
pub fn find_resource_map(game_dir: &Path) -> Result<PathBuf, SciError> {
    let targets = ["resource.map", "resmap.000"];

    for target in &targets {
        let exact = game_dir.join(target);
        if exact.exists() {
            return Ok(exact);
        }
    }

    // Case-insensitive search
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            for target in &targets {
                if name_str.eq_ignore_ascii_case(target) {
                    return Ok(entry.path());
                }
            }
        }
    }

    // Check subdirectories
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let subdir = entry.path();
                if let Ok(sub_entries) = fs::read_dir(&subdir) {
                    for sub_entry in sub_entries.flatten() {
                        let name = sub_entry.file_name();
                        let name_str = name.to_string_lossy();
                        for target in &targets {
                            if name_str.eq_ignore_ascii_case(target) {
                                return Ok(sub_entry.path());
                            }
                        }
                    }
                }
            }
        }
    }

    Err(SciError::InvalidResource(format!(
        "resource.map not found in {}",
        game_dir.display()
    )))
}
