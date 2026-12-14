//! meshoptimizer's vertex and index buffer codecs (versions 0 and 1, decoding only), the
//! compression of CS2's `MVTX` / `MIDX` blocks (a port of `vertexcodec.cpp` / `indexcodec.cpp`).

use crate::error::{Result, malformed};

const WHAT: &str = "meshopt";

const VERTEX_HEADER: u8 = 0xA0;
const VERTEX_BLOCK_SIZE_BYTES: usize = 8192;
const VERTEX_BLOCK_MAX_SIZE: usize = 256;
const BYTE_GROUP_SIZE: usize = 16;
const BYTE_GROUP_DECODE_LIMIT: usize = 24;
const TAIL_MIN_SIZE_V0: usize = 32;
const TAIL_MIN_SIZE_V1: usize = 24;
const BITS_V0: [u8; 4] = [0, 2, 4, 8];
const BITS_V1: [u8; 5] = [0, 1, 2, 4, 8];

fn unzigzag8(v: u8) -> u8 {
    (0u8.wrapping_sub(v & 1)) ^ (v >> 1)
}

fn unzigzag16(v: u16) -> u16 {
    (0u16.wrapping_sub(v & 1)) ^ (v >> 1)
}

fn vertex_block_size(vertex_size: usize) -> usize {
    ((VERTEX_BLOCK_SIZE_BYTES / vertex_size) & !(BYTE_GROUP_SIZE - 1)).min(VERTEX_BLOCK_MAX_SIZE)
}

/// One group of 16 values of `bits` bits each, with escapes to full bytes; returns the bytes read.
fn decode_bytes_group(data: &[u8], out: &mut [u8], bits: u8) -> Result<usize> {
    let short = || malformed(WHAT, "byte group past the end");
    match bits {
        0 => {
            out[..BYTE_GROUP_SIZE].fill(0);
            Ok(0)
        }
        8 => {
            out[..BYTE_GROUP_SIZE].copy_from_slice(data.get(..BYTE_GROUP_SIZE).ok_or_else(short)?);
            Ok(BYTE_GROUP_SIZE)
        }
        1 | 2 | 4 => {
            let header_len = usize::from(bits) * 2;
            let header = data.get(..header_len).ok_or_else(short)?;
            let per_byte = 8 / usize::from(bits);
            let sentinel = (1u8 << bits) - 1;
            let mut extra = header_len;
            for (h, &byte) in header.iter().enumerate() {
                // 1-bit groups store their bits in reverse order.
                let mut b = if bits == 1 { byte.reverse_bits() } else { byte };
                for i in 0..per_byte {
                    let enc = b >> (8 - bits);
                    b = b.checked_shl(u32::from(bits)).unwrap_or(0);
                    out[h * per_byte + i] = if enc == sentinel {
                        let v = *data.get(extra).ok_or_else(short)?;
                        extra += 1;
                        v
                    } else {
                        enc
                    };
                }
            }
            Ok(extra)
        }
        _ => Err(malformed(WHAT, format!("bit width {bits}"))),
    }
}

/// `out.len()` bytes (a multiple of 16) in groups whose widths a 2-bit header per group picks
/// from `bits`; returns the bytes read.
fn decode_bytes(data: &[u8], out: &mut [u8], bits: &[u8]) -> Result<usize> {
    let groups = out.len() / BYTE_GROUP_SIZE;
    let header_len = groups.div_ceil(4);
    let header = data.get(..header_len).ok_or_else(|| malformed(WHAT, "byte header past the end"))?;
    let mut pos = header_len;
    for g in 0..groups {
        if data.len() - pos < BYTE_GROUP_DECODE_LIMIT {
            return Err(malformed(WHAT, "byte groups past the end"));
        }
        let k = usize::from((header[g / 4] >> ((g % 4) * 2)) & 3);
        let width = *bits.get(k).ok_or_else(|| malformed(WHAT, "bit width index"))?;
        pos += decode_bytes_group(&data[pos..], &mut out[g * BYTE_GROUP_SIZE..], width)?;
    }
    Ok(pos)
}

/// Undoes the delta coding of `size`-byte channels over the 4 byte planes in `planes`.
#[allow(clippy::too_many_arguments)]
fn decode_deltas(size: usize, planes: &[u8], transposed: &mut [u8], count: usize, vertex_size: usize, last: &[u8], rot: u32) {
    let mut planes = planes;
    let mut last = last;
    for k in (0..4).step_by(size) {
        let mut p: u32 = 0;
        for (j, &b) in last.iter().take(size).enumerate() {
            p |= u32::from(b) << (8 * j);
        }
        let mut at = k;
        for i in 0..count {
            let mut v = 0u32;
            for j in 0..size {
                v |= u32::from(planes[i + count * j]) << (8 * j);
            }
            v = match size {
                1 => u32::from(unzigzag8(v as u8)).wrapping_add(p),
                2 => u32::from(unzigzag16(v as u16)).wrapping_add(p),
                _ => v.rotate_left(rot) ^ p,
            };
            for j in 0..size {
                transposed[at + j] = (v >> (j * 8)) as u8;
            }
            p = v;
            at += vertex_size;
        }
        planes = &planes[count * size..];
        last = &last[size..];
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_vertex_block(
    data: &[u8],
    out: &mut [u8],
    count: usize,
    vertex_size: usize,
    last: &mut [u8],
    channels: &[u8],
    version: u8,
) -> Result<usize> {
    let aligned = count.next_multiple_of(BYTE_GROUP_SIZE);
    let control_len = if version == 0 { 0 } else { vertex_size / 4 };
    let control = data.get(..control_len).ok_or_else(|| malformed(WHAT, "control bytes past the end"))?;
    let mut pos = control_len;
    let mut planes = vec![0u8; VERTEX_BLOCK_MAX_SIZE * 4];
    let mut transposed = vec![0u8; VERTEX_BLOCK_SIZE_BYTES];
    for k in (0..vertex_size).step_by(4) {
        let ctrl_byte = if version == 0 { 0 } else { control[k / 4] };
        for j in 0..4 {
            let plane = &mut planes[j * count..];
            match (ctrl_byte >> (j * 2)) & 3 {
                3 => {
                    // Literal bytes.
                    let src = data.get(pos..pos + count).ok_or_else(|| malformed(WHAT, "literal bytes past the end"))?;
                    plane[..count].copy_from_slice(src);
                    pos += count;
                }
                2 => plane[..count].fill(0),
                ctrl => {
                    let bits: &[u8] = if version == 0 { &BITS_V0 } else { &BITS_V1[usize::from(ctrl)..] };
                    pos += decode_bytes(&data[pos..], &mut plane[..aligned], bits)?;
                }
            }
        }
        let channel = if version == 0 { 0 } else { channels[k / 4] };
        let size = match channel & 3 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return Err(malformed(WHAT, "channel type")),
        };
        let rot = (32 - u32::from(channel >> 4)) & 31;
        decode_deltas(size, &planes, &mut transposed[k..], count, vertex_size, &last[k..], rot);
    }
    out[..count * vertex_size].copy_from_slice(&transposed[..count * vertex_size]);
    last.copy_from_slice(&transposed[vertex_size * (count - 1)..vertex_size * count]);
    Ok(pos)
}

/// `count` vertices of `vertex_size` bytes from a meshopt-encoded vertex buffer.
pub fn decode_vertex_buffer(count: usize, vertex_size: usize, buffer: &[u8]) -> Result<Vec<u8>> {
    if vertex_size == 0 || vertex_size > 256 || !vertex_size.is_multiple_of(4) {
        return Err(malformed(WHAT, format!("vertex size {vertex_size}")));
    }
    let header = *buffer.first().ok_or_else(|| malformed(WHAT, "empty vertex buffer"))?;
    if header & 0xF0 != VERTEX_HEADER || header & 0x0F > 1 {
        return Err(malformed(WHAT, format!("vertex header {header:#x}")));
    }
    let version = header & 0x0F;
    let data = &buffer[1..];
    let tail = vertex_size + if version == 0 { 0 } else { vertex_size / 4 };
    let tail_padded = tail.max(if version == 0 { TAIL_MIN_SIZE_V0 } else { TAIL_MIN_SIZE_V1 });
    if data.len() < tail_padded {
        return Err(malformed(WHAT, "vertex buffer shorter than its tail"));
    }
    let mut last = data[data.len() - tail..data.len() - tail + vertex_size].to_vec();
    let channels = if version == 0 { &[][..] } else { &data[data.len() - tail + vertex_size..data.len() - tail + vertex_size + vertex_size / 4] };
    let block = vertex_block_size(vertex_size);
    let mut out = vec![0u8; count * vertex_size];
    let mut pos = 0;
    let mut offset = 0;
    while offset < count {
        let n = block.min(count - offset);
        pos += decode_vertex_block(&data[pos..], &mut out[offset * vertex_size..], n, vertex_size, &mut last, channels, version)?;
        offset += n;
    }
    if data.len() - pos != tail_padded {
        return Err(malformed(WHAT, "vertex buffer tail size"));
    }
    Ok(out)
}

const INDEX_HEADER: u8 = 0xE0;

fn decode_vbyte(data: &[u8], pos: &mut usize) -> Result<u32> {
    let mut next = || -> Result<u32> {
        let b = *data.get(*pos).ok_or_else(|| malformed(WHAT, "index data past the end"))?;
        *pos += 1;
        Ok(u32::from(b))
    };
    let lead = next()?;
    if lead < 128 {
        return Ok(lead);
    }
    let mut result = lead & 127;
    let mut shift = 7;
    for _ in 0..4 {
        let group = next()?;
        result |= (group & 127) << shift;
        shift += 7;
        if group < 128 {
            break;
        }
    }
    Ok(result)
}

fn decode_index(data: &[u8], last: u32, pos: &mut usize) -> Result<u32> {
    let v = decode_vbyte(data, pos)?;
    Ok(last.wrapping_add((v >> 1) ^ 0u32.wrapping_sub(v & 1)))
}

/// `count` indices (a multiple of 3) from a meshopt-encoded index buffer, as `u32`.
pub fn decode_index_buffer(count: usize, buffer: &[u8]) -> Result<Vec<u32>> {
    if !count.is_multiple_of(3) {
        return Err(malformed(WHAT, "index count not a multiple of 3"));
    }
    let data_offset = 1 + count / 3;
    if buffer.len() < data_offset + 16 {
        return Err(malformed(WHAT, "index buffer too short"));
    }
    let header = buffer[0];
    if header & 0xF0 != INDEX_HEADER || header & 0x0F > 1 {
        return Err(malformed(WHAT, format!("index header {header:#x}")));
    }
    let version = header & 0x0F;
    let codes = &buffer[1..data_offset];
    let data = &buffer[data_offset..];
    let safe_end = data.len() - 16;
    let codeaux_table = &data[safe_end..];
    let mut edges = [(0u32, 0u32); 16];
    let mut vertices = [0u32; 16];
    let (mut edge_at, mut vertex_at) = (0usize, 0usize);
    let push_edge = |edges: &mut [(u32, u32); 16], at: &mut usize, a: u32, b: u32| {
        edges[*at] = (a, b);
        *at = (*at + 1) & 15;
    };
    let push_vertex = |vertices: &mut [u32; 16], at: &mut usize, v: u32, advance: bool| {
        vertices[*at] = v;
        *at = (*at + usize::from(advance)) & 15;
    };
    let (mut next, mut last) = (0u32, 0u32);
    let fec_max = if version >= 1 { 13 } else { 15 };
    let mut pos = 0usize;
    let mut out = Vec::with_capacity(count);
    for &code in codes {
        if code < 0xF0 {
            let fe = usize::from(code >> 4);
            let (a, b) = edges[(edge_at.wrapping_sub(1 + fe)) & 15];
            let fec = code & 15;
            let c;
            if fec < fec_max {
                let cf = vertices[(vertex_at.wrapping_sub(1 + usize::from(fec))) & 15];
                c = if fec == 0 { next } else { cf };
                next += u32::from(fec == 0);
                push_vertex(&mut vertices, &mut vertex_at, c, fec == 0);
            } else {
                if pos > safe_end {
                    return Err(malformed(WHAT, "index data truncated"));
                }
                c = if fec != 15 { last.wrapping_add(u32::from(fec) * 2).wrapping_sub(27) } else { decode_index(data, last, &mut pos)? };
                last = c;
                push_vertex(&mut vertices, &mut vertex_at, c, true);
            }
            push_edge(&mut edges, &mut edge_at, c, b);
            push_edge(&mut edges, &mut edge_at, a, c);
            out.extend_from_slice(&[a, b, c]);
        } else if code < 0xFE {
            let codeaux = codeaux_table[usize::from(code & 15)];
            let (feb, fec) = (usize::from(codeaux >> 4), usize::from(codeaux & 15));
            let a = next;
            next += 1;
            let bf = vertices[vertex_at.wrapping_sub(feb) & 15];
            let b = if feb == 0 { next } else { bf };
            next += u32::from(feb == 0);
            let cf = vertices[vertex_at.wrapping_sub(fec) & 15];
            let c = if fec == 0 { next } else { cf };
            next += u32::from(fec == 0);
            out.extend_from_slice(&[a, b, c]);
            push_vertex(&mut vertices, &mut vertex_at, a, true);
            push_vertex(&mut vertices, &mut vertex_at, b, feb == 0);
            push_vertex(&mut vertices, &mut vertex_at, c, fec == 0);
            push_edge(&mut edges, &mut edge_at, b, a);
            push_edge(&mut edges, &mut edge_at, c, b);
            push_edge(&mut edges, &mut edge_at, a, c);
        } else {
            if pos > safe_end {
                return Err(malformed(WHAT, "index data truncated"));
            }
            let codeaux = data[pos];
            pos += 1;
            let fea = if code == 0xFE { 0 } else { 15 };
            let (feb, fec) = (usize::from(codeaux >> 4), usize::from(codeaux & 15));
            if codeaux == 0 {
                next = 0;
            }
            let mut a = if fea == 0 {
                next += 1;
                next - 1
            } else {
                0
            };
            let mut b = if feb == 0 {
                next += 1;
                next - 1
            } else {
                vertices[vertex_at.wrapping_sub(feb) & 15]
            };
            let mut c = if fec == 0 {
                next += 1;
                next - 1
            } else {
                vertices[vertex_at.wrapping_sub(fec) & 15]
            };
            if fea == 15 {
                a = decode_index(data, last, &mut pos)?;
                last = a;
            }
            if feb == 15 {
                b = decode_index(data, last, &mut pos)?;
                last = b;
            }
            if fec == 15 {
                c = decode_index(data, last, &mut pos)?;
                last = c;
            }
            out.extend_from_slice(&[a, b, c]);
            push_vertex(&mut vertices, &mut vertex_at, a, true);
            push_vertex(&mut vertices, &mut vertex_at, b, feb == 0 || feb == 15);
            push_vertex(&mut vertices, &mut vertex_at, c, fec == 0 || fec == 15);
            push_edge(&mut edges, &mut edge_at, b, a);
            push_edge(&mut edges, &mut edge_at, c, b);
            push_edge(&mut edges, &mut edge_at, a, c);
        }
    }
    if pos != safe_end {
        return Err(malformed(WHAT, "index data length"));
    }
    Ok(out)
}
