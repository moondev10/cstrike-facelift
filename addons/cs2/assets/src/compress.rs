//! LZ4 blocks and zstd frames of an exactly known decompressed size, and Valve's own block
//! compression.

use crate::error::{Result, malformed};

/// One raw LZ4 block that decompresses to exactly `len` bytes.
pub(crate) fn lz4(input: &[u8], len: usize, what: &'static str) -> Result<Vec<u8>> {
    let mut out = vec![0; len];
    let n = lz4_flex::block::decompress_into(input, &mut out).map_err(|e| malformed(what, format!("LZ4: {e}")))?;
    if n != len {
        return Err(malformed(what, format!("LZ4 gave {n} bytes, expected {len}")));
    }
    Ok(out)
}

/// One or more zstd frames that decompress to exactly `len` bytes in total.
pub(crate) fn zstd(input: &[u8], len: usize, what: &'static str) -> Result<Vec<u8>> {
    let mut out = vec![0; len];
    if input.is_empty() && len == 0 {
        return Ok(out);
    }
    let n = ruzstd::decoding::FrameDecoder::new().decode_all(input, &mut out).map_err(|e| malformed(what, format!("zstd: {e}")))?;
    if n != len {
        return Err(malformed(what, format!("zstd gave {n} bytes, expected {len}")));
    }
    Ok(out)
}

/// zstd frames of an unknown decompressed size, at most `limit` bytes.
pub(crate) fn zstd_bounded(input: &[u8], limit: usize, what: &'static str) -> Result<Vec<u8>> {
    let mut out = vec![0; limit];
    let n = ruzstd::decoding::FrameDecoder::new().decode_all(input, &mut out).map_err(|e| malformed(what, format!("zstd: {e}")))?;
    out.truncate(n);
    Ok(out)
}

/// One zstd frame decompressing to exactly `len` bytes, with the dictionary `dict` (raw, as
/// stored with its magic number).
pub(crate) fn zstd_dict(input: &[u8], len: usize, dict: &[u8], what: &'static str) -> Result<Vec<u8>> {
    let mut decoder = ruzstd::decoding::FrameDecoder::new();
    let dict = ruzstd::decoding::Dictionary::decode_dict(dict).map_err(|e| malformed(what, format!("zstd dictionary: {e}")))?;
    decoder.add_dict(dict).map_err(|e| malformed(what, format!("zstd dictionary: {e}")))?;
    let mut out = vec![0; len];
    let n = decoder.decode_all(input, &mut out).map_err(|e| malformed(what, format!("zstd: {e}")))?;
    if n != len {
        return Err(malformed(what, format!("zstd gave {n} bytes, expected {len}")));
    }
    Ok(out)
}

/// `CBlockCompress::FastDecompress`: a size (its top bit set: what follows is the data as it
/// is), then groups of a 16-bit mask and its 16 items, each a byte as it is (bit clear) or a
/// 16-bit back reference (bit set: the upper 12 bits the distance less 1, the lower 4 the
/// length less 3), until the size is made.
pub(crate) fn block(input: &[u8], what: &'static str) -> Result<Vec<u8>> {
    let word = |at: usize| input.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let head = word(0).ok_or_else(|| malformed(what, "block without its size"))?;
    let size = (head & 0x7FFF_FFFF) as usize;
    if head & 0x8000_0000 != 0 {
        return input.get(4..4 + size).map(<[u8]>::to_vec).ok_or_else(|| malformed(what, "stored block past its end"));
    }
    let short = |at: usize| input.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| malformed(what, "block compression past its end"));
    let mut out = Vec::with_capacity(size);
    let mut at = 4;
    while out.len() < size {
        let mask = short(at)?;
        at += 2;
        for bit in 0..16 {
            if out.len() >= size {
                break;
            }
            if mask & (1 << bit) == 0 {
                out.push(*input.get(at).ok_or_else(|| malformed(what, "block compression past its end"))?);
                at += 1;
            } else {
                let item = short(at)?;
                at += 2;
                let back = usize::from(item >> 4) + 1;
                let len = usize::from(item & 0xF) + 3;
                let from = out.len().checked_sub(back).ok_or_else(|| malformed(what, "block compression refers before its start"))?;
                for k in 0..len {
                    let b = out[from + k];
                    out.push(b);
                }
            }
        }
    }
    out.truncate(size);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valve_block_compression_copies_bytes_and_repeats_what_came_before() {
        // 12 bytes: "ab", then 10 more repeating the last 2 back (one reference, 10 = 7 + 3).
        let packed = [12, 0, 0, 0, 0b100, 0, b'a', b'b', 0x17, 0x00];
        assert_eq!(block(&packed, "test").unwrap(), b"abababababab");
        // Stored as it is with the top bit.
        assert_eq!(block(&[3, 0, 0, 0x80, 1, 2, 3], "test").unwrap(), [1, 2, 3]);
        // A reference before the start is an error.
        assert!(block(&[4, 0, 0, 0, 1, 0, 0x10, 0], "test").is_err());
    }
}
