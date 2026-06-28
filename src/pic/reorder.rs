use crate::error::SciError;

/// PAL_SIZE = 256 mapping + 4 timestamp + 1024 palette entries = 1284
const PAL_SIZE: usize = 1284;
/// Extra magic size for embedded view header
const EXTRA_MAGIC_SIZE: usize = 15;

/// Reorder a decompressed SCI1/SCI01 PIC resource.
///
/// SCI1 PICs compressed with LZW (method 2 for SCI1, method 4 for SCI0)
/// have their data reordered after decompression.
///
/// Based on ScummVM's `reorderPic()` in engines/sci/resource/decompressor.cpp.
///
/// Input format (raw LZW output):
///   [0-1]:   view_size (u16 LE)
///   [2-3]:   view_start (u16 LE)
///   [4-5]:   cdata_size (u16 LE)
///   [6-12]:  viewdata (7 bytes)
///   [13..]:  palette (256*4=1024 bytes)
///   [...]:   optional priority/control data
///   [...]:   remaining data after view section
///   [...]:   cdata (compressed pixel data)
///   [...]:   RLE data
///
/// Output format:
///   FE 02 [256 mapping] [4 stamp] [1024 palette] [priority data] [vector data]
///   ... with embedded view at view_start
pub fn reorder_pic(data: &[u8]) -> Result<Vec<u8>, SciError> {
    if data.len() < 16 {
        return Err(SciError::InvalidPic("PIC data too small to reorder".into()));
    }

    // Check if this data is already a valid vector stream (no reordering needed)
    if data[0] == 0xFE || data[0] == 0xF0 || data[0] == 0xF2 || data[0] == 0xFB {
        return Ok(data.to_vec());
    }

    let view_size = u16::from_le_bytes([data[0], data[1]]) as usize;
    let view_start = u16::from_le_bytes([data[2], data[3]]) as usize;
    let cdata_size = u16::from_le_bytes([data[4], data[5]]) as usize;

    // viewdata is 7 bytes at offset 6
    let viewdata = &data[6..13];

    let mut seeker = 13; // past header + viewdata

    // Allocate output buffer
    let dsize = data.len();
    let mut dest = vec![0u8; dsize + PAL_SIZE + EXTRA_MAGIC_SIZE + 16];
    let mut writer = 0;

    // Write OPX SET_PALETTE header
    dest[writer] = 0xFE; // PIC_OP_OPX
    writer += 1;
    dest[writer] = 0x02; // PIC_OPX_SET_PALETTE
    writer += 1;

    // Write identity palette mapping (256 bytes)
    for i in 0..256 {
        dest[writer] = i as u8;
        writer += 1;
    }

    // Write palette stamp (4 bytes of zeros)
    writer += 4; // already zeroed

    // Copy palette data (256 * 4 = 1024 bytes)
    if seeker + 1024 > dsize {
        return Err(SciError::InvalidPic("PIC reorder: palette data truncated".into()));
    }
    dest[writer..writer + 1024].copy_from_slice(&data[seeker..seeker + 1024]);
    seeker += 1024;
    writer += 1024;

    // Copy data between palette and view_start (priority bands, control data, etc.)
    // view_start is relative to the output, PAL_SIZE+2 accounts for the OPX header + palette
    if view_start != PAL_SIZE + 2 {
        let extra = view_start - PAL_SIZE - 2;
        if seeker + extra > dsize {
            return Err(SciError::InvalidPic("PIC reorder: priority data truncated".into()));
        }
        dest[writer..writer + extra].copy_from_slice(&data[seeker..seeker + extra]);
        seeker += extra;
        writer += extra;
    }

    // Copy remaining data after the view section to the end of dest
    let after_view = view_size + view_start + EXTRA_MAGIC_SIZE;
    if dsize != after_view {
        let remaining = dsize - after_view;
        dest[after_view..after_view + remaining]
            .copy_from_slice(&data[seeker..seeker + remaining]);
        seeker += remaining;
    }

    // Read cdata (compressed pixel data used by RLE decoder)
    let cdata = data[seeker..seeker + cdata_size].to_vec();
    seeker += cdata_size;

    // Write embedded view at view_start position
    let _ = writer; // writer was advanced past priority data, now jump to view_start
    writer = view_start;
    dest[writer] = 0xFE; // PIC_OP_OPX
    writer += 1;
    dest[writer] = 0x01; // PIC_OPX_EMBEDDED_VIEW
    writer += 1;
    dest[writer] = 0; writer += 1; // padding
    dest[writer] = 0; writer += 1;
    dest[writer] = 0; writer += 1;

    // Write view_size + 8
    let vs8 = (view_size + 8) as u16;
    dest[writer] = vs8 as u8;
    dest[writer + 1] = (vs8 >> 8) as u8;
    writer += 2;

    // Write viewdata (7 bytes)
    dest[writer..writer + 7].copy_from_slice(viewdata);
    writer += 7;

    // Padding byte
    dest[writer] = 0;
    writer += 1;

    // Decode RLE data using seeker (rle stream) and cdata (literal stream)
    let rle_data = &data[seeker..];
    decode_rle_pic(rle_data, &cdata, &mut dest[writer..], view_size);

    // ScummVM doesn't explicitly truncate - the dest buffer was pre-allocated
    // at dsize. The total output is dsize bytes.
    dest.truncate(dsize);

    // Ensure terminator
    if dest.last() != Some(&0xFF) {
        dest.push(0xFF);
    }

    Ok(dest)
}

/// Decode RLE data for PIC reordering.
/// rledata = control/RLE stream, pixeldata = literal pixel data stream
///
/// Based on ScummVM's DecompressorLZW::decodeRLE.
///
/// The control byte is written directly to output, then additional data
/// is appended based on the top 2 bits:
///   0x00 or 0x40: copy `control` bytes from pixel stream
///   0x80:         copy 1 byte from pixel stream
///   0xC0:         nothing (control byte only)
fn decode_rle_pic(rle_data: &[u8], pixel_data: &[u8], output: &mut [u8], size: usize) {
    let mut rle_pos = 0;
    let mut pix_pos = 0;
    let mut out_pos = 0;

    while out_pos < size {
        if rle_pos >= rle_data.len() {
            break;
        }

        let control = rle_data[rle_pos];
        rle_pos += 1;

        // Write the control byte itself to output
        if out_pos < output.len() {
            output[out_pos] = control;
        }
        out_pos += 1;

        match control & 0xC0 {
            0x00 | 0x40 => {
                // Copy `control` literal bytes from pixel stream
                let count = control as usize;
                for _ in 0..count {
                    if out_pos >= size || out_pos >= output.len() || pix_pos >= pixel_data.len() {
                        break;
                    }
                    output[out_pos] = pixel_data[pix_pos];
                    pix_pos += 1;
                    out_pos += 1;
                }
            }
            0x80 => {
                // Copy 1 byte from pixel stream
                if out_pos < size && out_pos < output.len() && pix_pos < pixel_data.len() {
                    output[out_pos] = pixel_data[pix_pos];
                    pix_pos += 1;
                    out_pos += 1;
                }
            }
            _ => {
                // 0xC0: control byte only, nothing more
            }
        }
    }
}
