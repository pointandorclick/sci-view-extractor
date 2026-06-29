use crate::error::SciError;
use crate::resource::SciVersion;

/// Decompress data using the specified SCI compression method.
///
/// The compression method field in the resource header has different meanings
/// depending on the SCI version (matching ScummVM's readResourceInfo):
///
/// SCI0/SCI01:                    SCI1/SCI1.1:
///   0 = None                       0 = None
///   1 = LZW (SCI0 style)          1 = Huffman
///   2 = Huffman                    2 = LZW1 (SCI1 style)
///   3 = LZW1 + View reorder       3 = LZW1 + View reorder
///   4 = LZW1 + Pic reorder        4 = LZW1 + Pic reorder
///   18/19/20 = DCL                 18/19/20 = DCL
pub fn decompress(
    data: &[u8],
    method: u16,
    unpacked_size: usize,
    version: SciVersion,
) -> Result<Vec<u8>, SciError> {
    match method {
        0 => Ok(data.to_vec()),
        1 => match version {
            SciVersion::Sci0 => decompress_lzw0(data, unpacked_size),
            _ => decompress_huffman(data, unpacked_size),
        },
        2 => match version {
            SciVersion::Sci0 => decompress_huffman(data, unpacked_size),
            _ => decompress_lzw1(data, unpacked_size),
        },
        3 => decompress_lzw1(data, unpacked_size), // + view reorder (not needed for PICs)
        4 => decompress_lzw1(data, unpacked_size), // + pic reorder (handled separately)
        18 | 19 | 20 => decompress_dcl(data, unpacked_size),
        32 => decompress_lzs(data, unpacked_size),
        _ => Err(SciError::DecompressionError(format!(
            "Unknown compression method {method}"
        ))),
    }
}

/// STACpack / LZS decompression for SCI32 resources.
/// Based on the LZS algorithm (RFC 1974) as implemented in ScummVM.
///
/// ScummVM pre-allocates a zeroed output buffer and uses signed arithmetic
/// for back-references. A back-reference offset exceeding the current write
/// position reads zeroed bytes from before the logical start of the buffer.
/// We emulate this by using a pre-allocated zeroed buffer and a write cursor.
fn decompress_lzs(data: &[u8], unpacked_size: usize) -> Result<Vec<u8>, SciError> {
    let mut reader = BitReaderMsb::new(data);
    let mut output = vec![0u8; unpacked_size];
    let mut wrote = 0usize;

    loop {
        if wrote >= unpacked_size {
            break;
        }

        let control = reader.read_bits(1)?;
        if control == 1 {
            // Compressed reference
            let is_short = reader.read_bits(1)?;
            let offs: usize;
            if is_short == 1 {
                // 7-bit offset
                offs = reader.read_bits(7)? as usize;
                if offs == 0 {
                    // End marker
                    break;
                }
            } else {
                // 11-bit offset
                offs = reader.read_bits(11)? as usize;
            }

            let clen = lzs_get_comp_len(&mut reader)?;
            if clen == 0 {
                return Err(SciError::DecompressionError(
                    "LZS: length mismatch".into(),
                ));
            }

            // Copy from history buffer. If offs > wrote, the source bytes
            // are from the zeroed region before the logical start (matching
            // ScummVM's signed arithmetic on a pre-zeroed buffer).
            let hpos = wrote.wrapping_sub(offs);
            for i in 0..clen as usize {
                if wrote >= unpacked_size {
                    break;
                }
                let src = hpos.wrapping_add(i);
                let b = if src < unpacked_size { output[src] } else { 0 };
                output[wrote] = b;
                wrote += 1;
            }
        } else {
            // Literal byte
            let byte = reader.read_bits(8)? as u8;
            output[wrote] = byte;
            wrote += 1;
        }
    }

    Ok(output)
}

/// Read a compressed length value for LZS decompression.
fn lzs_get_comp_len(reader: &mut BitReaderMsb) -> Result<u32, SciError> {
    match reader.read_bits(2)? {
        0 => Ok(2),
        1 => Ok(3),
        2 => Ok(4),
        _ => {
            match reader.read_bits(2)? {
                0 => Ok(5),
                1 => Ok(6),
                2 => Ok(7),
                _ => {
                    let mut clen = 8u32;
                    loop {
                        let nibble = reader.read_bits(4)?;
                        clen += nibble;
                        if nibble != 0xF {
                            break;
                        }
                    }
                    Ok(clen)
                }
            }
        }
    }
}

/// DCL (PKWARE Data Compression Library) decompression using the `explode` crate.
fn decompress_dcl(data: &[u8], _unpacked_size: usize) -> Result<Vec<u8>, SciError> {
    explode::explode(data)
        .map_err(|e| SciError::DecompressionError(format!("DCL decompression failed: {e}")))
}

/// Sierra's SCI0 LZW decompression (LSB-first, no "early change" bug).
fn decompress_lzw0(data: &[u8], unpacked_size: usize) -> Result<Vec<u8>, SciError> {
    let mut output = Vec::with_capacity(unpacked_size);
    let mut reader = BitReaderLsb::new(data);

    const TOKEN_RESET: u16 = 256;
    const TOKEN_END: u16 = 257;
    const FIRST_CODE: u16 = 258;
    const MAX_TABLE: usize = 4096;
    const MAX_BITS: u32 = 12;

    let mut num_bits: u32 = 9;
    let mut next_code: u16 = FIRST_CODE;
    let mut code_limit: u16 = 1u16 << num_bits; // No early change for SCI0

    // String table: stores offset and length into the output buffer
    let mut str_offsets = vec![0u16; MAX_TABLE];
    let mut str_lengths = vec![0u16; MAX_TABLE];

    loop {
        if output.len() >= unpacked_size {
            break;
        }

        let code = reader.read_bits(num_bits)? as u16;

        if code == TOKEN_END {
            break;
        }

        if code == TOKEN_RESET {
            num_bits = 9;
            next_code = FIRST_CODE;
            code_limit = 1u16 << num_bits;
            continue;
        }

        if code >= next_code {
            return Err(SciError::DecompressionError(format!(
                "LZW0: code {code} >= next_code {next_code}"
            )));
        }

        let new_string_offset = output.len() as u16;

        if code <= 255 {
            output.push(code as u8);
        } else {
            let off = str_offsets[code as usize] as usize;
            let len = str_lengths[code as usize] as usize;
            for i in 0..len {
                if output.len() >= unpacked_size {
                    break;
                }
                let b = output[off + i];
                output.push(b);
            }
        }

        if (next_code as usize) < MAX_TABLE {
            if next_code == code_limit && num_bits < MAX_BITS {
                num_bits += 1;
                code_limit = 1u16 << num_bits;
            }

            str_offsets[next_code as usize] = new_string_offset;
            str_lengths[next_code as usize] = (output.len() as u16) - new_string_offset + 1;
            next_code += 1;
        }
    }

    output.truncate(unpacked_size);
    Ok(output)
}

/// Sierra's SCI01/SCI1 LZW decompression (MSB-first, "early change" bug).
fn decompress_lzw1(data: &[u8], unpacked_size: usize) -> Result<Vec<u8>, SciError> {
    let mut output = Vec::with_capacity(unpacked_size);
    let mut reader = BitReaderMsb::new(data);

    const TOKEN_RESET: u16 = 256;
    const TOKEN_END: u16 = 257;
    const FIRST_CODE: u16 = 258;
    const MAX_TABLE: usize = 4096;
    const MAX_BITS: u32 = 12;

    let mut num_bits: u32 = 9;
    let mut next_code: u16 = FIRST_CODE;
    let mut code_limit: u16 = (1u16 << num_bits) - 1;

    let mut dict_prefix = vec![0u16; MAX_TABLE];
    let mut dict_append = vec![0u8; MAX_TABLE];

    let mut old_code: Option<u16> = None;
    let mut decode_stack = Vec::with_capacity(MAX_TABLE);

    loop {
        if output.len() >= unpacked_size {
            break;
        }

        let code = reader.read_bits(num_bits)? as u16;

        if code == TOKEN_END {
            break;
        }

        if code == TOKEN_RESET {
            num_bits = 9;
            next_code = FIRST_CODE;
            code_limit = (1u16 << num_bits) - 1;
            old_code = None;
            continue;
        }

        let first_byte: u8;

        if code < 256 {
            first_byte = code as u8;
            output.push(first_byte);
        } else if code < next_code {
            first_byte =
                decode_chain(&dict_prefix, &dict_append, code, &mut output, &mut decode_stack);
        } else if code == next_code {
            let old = old_code.ok_or_else(|| {
                SciError::DecompressionError("LZW1: cScSc with no previous code".into())
            })?;
            first_byte =
                decode_chain(&dict_prefix, &dict_append, old, &mut output, &mut decode_stack);
            output.push(first_byte);
        } else {
            return Err(SciError::DecompressionError(format!(
                "LZW1: code {code} > next_code {next_code}"
            )));
        }

        if let Some(old) = old_code {
            if (next_code as usize) < MAX_TABLE {
                dict_prefix[next_code as usize] = old;
                dict_append[next_code as usize] = first_byte;
                next_code += 1;

                if next_code >= code_limit && num_bits < MAX_BITS {
                    num_bits += 1;
                    code_limit = (1u16 << num_bits) - 1;
                }
            }
        }

        old_code = Some(code);
    }

    // Pad output to unpacked_size if LZW stream ended early (TOKEN_END before
    // all bytes emitted). ScummVM allocates nUnpacked bytes and zeros are left
    // in the buffer after the LZW data. This matters for method 4 (PIC reorder)
    // where reorderPic operates on the full nUnpacked buffer.
    output.resize(unpacked_size, 0);
    output.truncate(unpacked_size);
    Ok(output)
}

/// Decode an LZW dictionary chain, outputting the string and returning its first byte.
fn decode_chain(
    prefix: &[u16],
    append: &[u8],
    mut code: u16,
    output: &mut Vec<u8>,
    stack: &mut Vec<u8>,
) -> u8 {
    stack.clear();

    while code >= 258 {
        stack.push(append[code as usize]);
        code = prefix[code as usize];
    }

    let first_byte = code as u8;
    output.push(first_byte);

    for &b in stack.iter().rev() {
        output.push(b);
    }

    first_byte
}

/// Sierra Huffman decompression (compression methods 1, 3, 4).
///
/// Format: numnodes(1) + terminator(1) + nodes(numnodes*2) + compressed data
/// The node table is a binary tree walked bit-by-bit (MSB-first).
/// Each node is 2 bytes: [value, children].
/// If children == 0, this is a leaf: return value as u16.
/// Otherwise: if bit==1, use lower 4 bits; if bit==0, use upper 4 bits.
/// The child offset is (nibble * 2) bytes from the start of the node table.
/// If the nibble is 0 on a right branch, read 8 bits as a literal | 0x100.
fn decompress_huffman(data: &[u8], unpacked_size: usize) -> Result<Vec<u8>, SciError> {
    if data.len() < 2 {
        return Err(SciError::DecompressionError("Huffman: data too small".into()));
    }

    let numnodes = data[0] as usize;
    let terminator = data[1] as u16 | 0x100;

    let table_size = numnodes * 2;
    if data.len() < 2 + table_size {
        return Err(SciError::DecompressionError("Huffman: node table truncated".into()));
    }

    let nodes = &data[2..2 + table_size];
    let compressed = &data[2 + table_size..];

    let mut reader = BitReaderMsb::new(compressed);
    let mut output = Vec::with_capacity(unpacked_size);

    loop {
        if output.len() >= unpacked_size {
            break;
        }

        // Walk the Huffman tree
        let mut node_offset = 0usize;
        let c: u16 = loop {
            if node_offset + 1 >= nodes.len() {
                // Out of bounds - treat as end of data
                break 0xFFFF;
            }

            let children = nodes[node_offset + 1];
            if children == 0 {
                // Leaf node: value is just the first byte
                break nodes[node_offset] as u16;
            }

            let bit = reader.read_bits(1).unwrap_or(0);
            let next = if bit != 0 {
                let nibble = children & 0x0F;
                if nibble == 0 {
                    // Read a raw byte
                    let raw = reader.read_bits(8).unwrap_or(0) as u16;
                    break raw | 0x100;
                }
                nibble
            } else {
                children >> 4
            };

            // Relative advance (matching ScummVM: node += next << 1)
            node_offset += (next as usize) * 2;
        };

        if c == terminator {
            break;
        }

        output.push(c as u8);
    }

    output.truncate(unpacked_size);
    Ok(output)
}

/// MSB-first bit reader for Sierra's LZW1 decompression.
struct BitReaderMsb<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bits_left: u32,
    current: u32,
}

impl<'a> BitReaderMsb<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bits_left: 0,
            current: 0,
        }
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, SciError> {
        let mut result: u32 = 0;
        let mut bits_needed = count;

        while bits_needed > 0 {
            if self.bits_left == 0 {
                if self.byte_pos >= self.data.len() {
                    return Err(SciError::DecompressionError(
                        "LZW1: unexpected end of data".into(),
                    ));
                }
                self.current = self.data[self.byte_pos] as u32;
                self.byte_pos += 1;
                self.bits_left = 8;
            }

            let take = bits_needed.min(self.bits_left);
            let shift = self.bits_left - take;
            let mask = ((1u32 << take) - 1) << shift;
            let bits = (self.current & mask) >> shift;

            result = (result << take) | bits;
            self.bits_left -= take;
            bits_needed -= take;
        }

        Ok(result)
    }
}

/// LSB-first bit reader for Sierra's SCI0 LZW decompression.
struct BitReaderLsb<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bits_left: u32,
    current: u32,
}

impl<'a> BitReaderLsb<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bits_left: 0,
            current: 0,
        }
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, SciError> {
        let mut result: u32 = 0;
        let mut bits_read = 0u32;

        while bits_read < count {
            if self.bits_left == 0 {
                if self.byte_pos >= self.data.len() {
                    return Err(SciError::DecompressionError(
                        "LZW0: unexpected end of data".into(),
                    ));
                }
                self.current = self.data[self.byte_pos] as u32;
                self.byte_pos += 1;
                self.bits_left = 8;
            }

            let take = (count - bits_read).min(self.bits_left);
            let mask = (1u32 << take) - 1;
            let bits = self.current & mask;

            result |= bits << bits_read;
            self.current >>= take;
            self.bits_left -= take;
            bits_read += take;
        }

        Ok(result)
    }
}
