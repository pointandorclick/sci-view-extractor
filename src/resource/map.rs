use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::error::SciError;
use crate::resource::{ResourceEntry, SciVersion};

/// Parsed resource map with version info and entries grouped by type.
pub struct ResourceMap {
    pub version: SciVersion,
    pub entries: Vec<ResourceEntry>,
}

impl ResourceMap {
    /// Parse a resource.map file, auto-detecting SCI version.
    pub fn parse(path: &Path) -> Result<Self, SciError> {
        let data = fs::read(path)?;

        if data.len() < 6 {
            return Err(SciError::InvalidMap("File too small".into()));
        }

        // SCI0 detection: last 6 bytes are all 0xFF
        let len = data.len();
        if len >= 6 && data[len - 6..].iter().all(|&b| b == 0xFF) {
            return Self::parse_sci0(&data);
        }

        // Parse SCI1/SCI1.1 type directory
        let (type_dir, version) = parse_type_directory(&data)?;
        let entries = parse_resource_entries(&data, &type_dir, version)?;

        Ok(ResourceMap { version, entries })
    }

    /// Parse an SCI0 resource map.
    fn parse_sci0(data: &[u8]) -> Result<Self, SciError> {
        let mut entries = Vec::new();
        let mut pos = 0;

        while pos + 5 < data.len() {
            let type_number = u16::from_le_bytes([data[pos], data[pos + 1]]);

            // Check for terminator (0xFFFF)
            if type_number == 0xFFFF {
                break;
            }

            let res_type = (type_number >> 11) as u8;
            let res_number = type_number & 0x07FF;

            let offset_packed = u32::from_le_bytes([
                data[pos + 2],
                data[pos + 3],
                data[pos + 4],
                data[pos + 5],
            ]);

            let volume = ((offset_packed >> 28) & 0x0F) as u8;
            let offset = offset_packed & 0x0FFF_FFFF;

            // Convert SCI0 type (0-based) to standard 0x80-based
            entries.push(ResourceEntry {
                resource_type: res_type + 0x80,
                number: res_number,
                volume,
                offset,
            });

            pos += 6;
        }

        Ok(ResourceMap {
            version: SciVersion::Sci0,
            entries,
        })
    }

    /// Get all PIC resource entries.
    pub fn pic_entries(&self) -> Vec<&ResourceEntry> {
        self.entries
            .iter()
            .filter(|e| e.resource_type == 0x81)
            .collect()
    }

    /// Get all palette resource entries.
    pub fn palette_entries(&self) -> Vec<&ResourceEntry> {
        self.entries
            .iter()
            .filter(|e| e.resource_type == 0x8B)
            .collect()
    }

    /// Get a specific palette resource entry by number.
    pub fn palette_entry(&self, number: u16) -> Option<&ResourceEntry> {
        self.entries
            .iter()
            .find(|e| e.resource_type == 0x8B && e.number == number)
    }
}

/// A type directory entry: maps a resource type byte to its lookup table offset.
#[derive(Debug)]
struct TypeDirEntry {
    type_byte: u8,
    offset: u16,
}

/// Parse the 3-byte type directory entries at the start of the map.
fn parse_type_directory(data: &[u8]) -> Result<(Vec<TypeDirEntry>, SciVersion), SciError> {
    let mut entries = Vec::new();
    let mut pos = 0;

    // Detect SCI32 vs SCI1/SCI1.1: SCI32 uses low-byte types (0x00-0x1B),
    // SCI1/SCI1.1 uses high-byte types (0x80-0x91).
    let is_sci32 = data.first().map_or(false, |&b| b < 0x80 && b != 0xFF);

    while pos + 2 < data.len() {
        let type_byte = data[pos];

        if type_byte == 0xFF {
            break;
        }

        if is_sci32 {
            // SCI32: type bytes are 0x00-0x1B, validate via ResourceType mapping
            if type_byte > 0x1B {
                return Err(SciError::InvalidMap(format!(
                    "Invalid SCI32 type byte {:#04x} at offset {pos}",
                    type_byte
                )));
            }
        } else {
            // SCI1/SCI1.1: type bytes are 0x80-0x91
            if type_byte < 0x80 {
                return Err(SciError::InvalidMap(format!(
                    "Invalid type byte {:#04x} at offset {pos}",
                    type_byte
                )));
            }
        }

        let offset = u16::from_le_bytes([data[pos + 1], data[pos + 2]]);
        entries.push(TypeDirEntry { type_byte, offset });
        pos += 3;
    }

    if entries.is_empty() {
        return Err(SciError::InvalidMap("No type directory entries".into()));
    }

    if is_sci32 {
        return Ok((entries, SciVersion::Sci32));
    }

    let version = detect_version(&entries, data.len())?;

    Ok((entries, version))
}

/// Detect whether this is SCI1 (6-byte entries) or SCI1.1 (5-byte entries).
fn detect_version(dir: &[TypeDirEntry], file_size: usize) -> Result<SciVersion, SciError> {
    let mut offsets: Vec<u16> = dir.iter().map(|e| e.offset).collect();
    offsets.push(file_size as u16);
    offsets.sort();
    offsets.dedup();

    for i in 0..offsets.len() - 1 {
        let size = (offsets[i + 1] - offsets[i]) as usize;
        if size == 0 {
            continue;
        }
        if size % 5 == 0 && size % 6 != 0 {
            return Ok(SciVersion::Sci11);
        }
        if size % 6 == 0 && size % 5 != 0 {
            return Ok(SciVersion::Sci1);
        }
    }

    Ok(SciVersion::Sci1)
}

/// Parse resource entries from the lookup tables for all types.
fn parse_resource_entries(
    data: &[u8],
    type_dir: &[TypeDirEntry],
    version: SciVersion,
) -> Result<Vec<ResourceEntry>, SciError> {
    let mut sorted_offsets: Vec<u16> = type_dir.iter().map(|e| e.offset).collect();
    sorted_offsets.sort();
    sorted_offsets.dedup();

    let mut offset_to_end: HashMap<u16, u16> = HashMap::new();
    for i in 0..sorted_offsets.len() {
        let end = if i + 1 < sorted_offsets.len() {
            sorted_offsets[i + 1]
        } else {
            data.len() as u16
        };
        offset_to_end.insert(sorted_offsets[i], end);
    }

    let mut entries = Vec::new();
    let entry_size: usize = match version {
        SciVersion::Sci1 => 6,
        SciVersion::Sci11 | SciVersion::Sci32 => 5,
        SciVersion::Sci0 => unreachable!(),
    };

    for dir_entry in type_dir {
        let start = dir_entry.offset as usize;
        let end = *offset_to_end.get(&dir_entry.offset).unwrap_or(&0) as usize;

        let mut pos = start;
        while pos + entry_size <= end {
            let number = u16::from_le_bytes([data[pos], data[pos + 1]]);

            let (volume, offset) = match version {
                SciVersion::Sci1 => {
                    let packed = u32::from_le_bytes([
                        data[pos + 2],
                        data[pos + 3],
                        data[pos + 4],
                        data[pos + 5],
                    ]);
                    let vol = (packed >> 28) as u8;
                    let off = packed & 0x0FFF_FFFF;
                    (vol, off)
                }
                SciVersion::Sci11 | SciVersion::Sci32 => {
                    let raw = data[pos + 2] as u32
                        | ((data[pos + 3] as u32) << 8)
                        | ((data[pos + 4] as u32) << 16);
                    let off = raw << 1;
                    (0u8, off)
                }
                SciVersion::Sci0 => unreachable!(),
            };

            // SCI32 stores type bytes as 0x00-0x1B; convert to standard 0x80-based
            let resource_type = if version == SciVersion::Sci32 {
                dir_entry.type_byte + 0x80
            } else {
                dir_entry.type_byte
            };

            entries.push(ResourceEntry {
                resource_type,
                number,
                volume,
                offset,
            });

            pos += entry_size;
        }
    }

    Ok(entries)
}
