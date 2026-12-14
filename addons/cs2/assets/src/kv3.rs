//! Binary KeyValues3, versions 2 to 5 (`\x0N3VK`): the typed tree every Source 2 resource keeps
//! its data in.
//!
//! The values are split by width into lanes (1, 2, 4 and 8 bytes), with a separate stream of type
//! bytes, a string table and binary blobs; version 5 moves the value lanes into a second buffer
//! and leaves the first one to the strings and an auxiliary lane set for some typed arrays.
//! Text KV3 (model keyvalues) is read by [`parse_text`].

mod text;

use std::fmt;

use crate::compress;
use crate::error::{Reader, Result, malformed, slice};
pub use text::parse_text;

const WHAT: &str = "KV3";
const TRAILER: u32 = 0xFFEE_DD00;
/// Nesting deeper than this is refused instead of exhausting the stack.
const MAX_DEPTH: u32 = 256;
/// LZ4 blobs are chained frames that may reference the previous 64 KiB of output.
const LZ4_WINDOW: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    String(String),
    Blob(Vec<u8>),
    Array(Vec<Value>),
    /// Members in file order; a repeated name means the last one.
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(members) => members.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Value::Int(i) => Some(i),
            Value::UInt(u) => i64::try_from(u).ok(),
            Value::Bool(b) => Some(i64::from(b)),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::Float(f) => Some(f),
            Value::Int(i) => Some(i as f64),
            Value::UInt(u) => Some(u as f64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            Value::Int(i) => Some(i != 0),
            Value::UInt(u) => Some(u != 0),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_blob(&self) -> Option<&[u8]> {
        match self {
            Value::Blob(b) => Some(b),
            _ => None,
        }
    }

    pub fn members(&self) -> &[(String, Value)] {
        match self {
            Value::Object(m) => m,
            _ => &[],
        }
    }

    /// `get(key)` as a string.
    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    /// `get(key)` as an integer.
    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Value::as_i64)
    }

    /// `get(key)` as a float.
    pub fn float(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    /// `get(key)` as an array; missing means empty.
    pub fn array(&self, key: &str) -> &[Value] {
        self.get(key).and_then(Value::as_array).unwrap_or(&[])
    }

    /// `get(key)` as floats (an array of numbers).
    pub fn floats(&self, key: &str) -> Vec<f32> {
        self.array(key).iter().filter_map(Value::as_f64).map(|f| f as f32).collect()
    }
}

/// KV3-like text, for inspection: long arrays and blobs are summarised (`{:#}`: arrays whole).
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_value(f, self, 0)
    }
}

fn write_value(f: &mut fmt::Formatter<'_>, v: &Value, indent: usize) -> fmt::Result {
    const SHOWN: usize = 12;
    let shown = if f.alternate() { usize::MAX / 4 } else { SHOWN };
    let pad = "  ".repeat(indent + 1);
    match v {
        Value::Null => write!(f, "null"),
        Value::Bool(b) => write!(f, "{b}"),
        Value::Int(i) => write!(f, "{i}"),
        Value::UInt(u) => write!(f, "{u}"),
        Value::Float(x) => write!(f, "{x}"),
        Value::String(s) => write!(f, "{s:?}"),
        Value::Blob(b) => write!(f, "#[{} bytes]", b.len()),
        Value::Array(a) if a.iter().all(|e| !matches!(e, Value::Array(_) | Value::Object(_))) => {
            write!(f, "[")?;
            for (i, e) in a.iter().take(shown).enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_value(f, e, indent)?;
            }
            if a.len() > shown {
                write!(f, ", …{} more", a.len() - shown)?;
            }
            write!(f, "]")
        }
        Value::Array(a) => {
            writeln!(f, "[")?;
            for e in a.iter().take(shown * 4) {
                write!(f, "{pad}")?;
                write_value(f, e, indent + 1)?;
                writeln!(f, ",")?;
            }
            if a.len() > shown * 4 {
                writeln!(f, "{pad}…{} more", a.len() - shown * 4)?;
            }
            write!(f, "{}]", "  ".repeat(indent))
        }
        Value::Object(m) => {
            writeln!(f, "{{")?;
            for (k, e) in m {
                write!(f, "{pad}{k} = ")?;
                write_value(f, e, indent + 1)?;
                writeln!(f)?;
            }
            write!(f, "{}}}", "  ".repeat(indent))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compression {
    None,
    Lz4,
    Zstd,
}

/// Decodes a binary KV3 block.
pub fn parse(data: &[u8]) -> Result<Value> {
    let mut r = Reader::new(data, WHAT);
    let magic = r.u32()?;
    if magic & 0xFFFF_FF00 != 0x4B56_3300 {
        return Err(malformed(WHAT, format!("magic {magic:#x}")));
    }
    let version = (magic & 0xFF) as u8;
    if !(2..=5).contains(&version) {
        return Err(malformed(WHAT, format!("version {version}")));
    }
    let _format = r.bytes(16)?;
    let compression = match r.u32()? {
        0 => Compression::None,
        1 => Compression::Lz4,
        2 => Compression::Zstd,
        m => return Err(malformed(WHAT, format!("compression method {m}"))),
    };
    if r.u16()? != 0 {
        return Err(malformed(WHAT, "compression dictionary"));
    }
    let frame_size = usize::from(r.u16()?);
    let count = |r: &mut Reader| -> Result<usize> { usize::try_from(r.i32()?).map_err(|_| malformed(WHAT, "negative count")) };
    let bytes1 = count(&mut r)?;
    let bytes4 = count(&mut r)?;
    let bytes8 = count(&mut r)?;
    let types = count(&mut r)?;
    let _objects = r.u16()?;
    let _arrays = r.u16()?;
    let uncompressed_total = count(&mut r)?;
    let compressed_total = count(&mut r)?;
    let blob_count = count(&mut r)?;
    let blob_bytes = count(&mut r)?;
    let (bytes2, _blob_sizes_bytes) = if version >= 4 { (count(&mut r)?, count(&mut r)?) } else { (0, 0) };
    let v5 = if version >= 5 {
        Some(V5Header {
            uncompressed1: count(&mut r)?,
            compressed1: count(&mut r)?,
            uncompressed2: count(&mut r)?,
            compressed2: count(&mut r)?,
            bytes1: count(&mut r)?,
            bytes2: count(&mut r)?,
            bytes4: count(&mut r)?,
            bytes8: count(&mut r)?,
            objects: {
                let _nodes = r.i32()?;
                let objects = count(&mut r)?;
                let _arrays = r.i32()?;
                let _elements = r.i32()?;
                objects
            },
        })
    } else {
        None
    };
    let (uncompressed1, compressed1) = v5.as_ref().map_or((uncompressed_total, compressed_total), |h| (h.uncompressed1, h.compressed1));
    // Before version 5, zstd keeps the buffer and the blobs as two frames read together.
    let zstd_blobs_in_buffer1 = version < 5 && compression == Compression::Zstd;
    let decompressed1 = if zstd_blobs_in_buffer1 { uncompressed1 + blob_bytes } else { uncompressed1 };
    let buffer1 = read_buffer(&mut r, compression, decompressed1, compressed1)?;
    let main1 = &buffer1[..uncompressed1];

    let mut off = 0;
    let mut lanes1 = Lanes::cut(main1, &mut off, [bytes1, bytes2, bytes4, bytes8], version < 5)?;
    let string_count = usize::try_from(lanes1.b4.i32()?).map_err(|_| malformed(WHAT, "negative string count"))?;

    let (strings, types_data, blob_sizes, main, aux, object_lengths);
    if let Some(h) = &v5 {
        strings = read_strings(&mut lanes1.b1, string_count)?;
        let buffer2 = read_buffer(&mut r, compression, h.uncompressed2, h.compressed2)?;
        let mut off = h.objects * 4;
        object_lengths = Some(Cursor::new(slice(&buffer2, 0, off, WHAT)?));
        let lanes2 = Lanes::cut(&buffer2, &mut off, [h.bytes1, h.bytes2, h.bytes4, h.bytes8], false)?;
        types_data = slice(&buffer2, off, types, WHAT)?.to_vec();
        off += types;
        blob_sizes = buffer2.get(off..).unwrap_or_default().to_vec();
        main = lanes2;
        aux = Some(lanes1);
    } else {
        let mut region = Cursor::new(main1.get(off..).unwrap_or_default());
        strings = read_strings(&mut region, string_count)?;
        let strings_len = region.pos;
        let types_len = types.checked_sub(strings_len).ok_or_else(|| malformed(WHAT, "type count"))?;
        types_data = region.take(types_len)?.to_vec();
        blob_sizes = region.rest().to_vec();
        main = lanes1;
        aux = None;
        object_lengths = None;
    }
    let mut blob_sizes = Cursor::new(&blob_sizes);
    let blobs = if blob_count > 0 {
        let lengths = (0..blob_count).map(|_| blob_sizes.i32().and_then(|n| usize::try_from(n).map_err(|_| malformed(WHAT, "blob length")))).collect::<Result<Vec<_>>>()?;
        if blob_sizes.u32()? != TRAILER {
            return Err(malformed(WHAT, "blob table trailer"));
        }
        if lengths.iter().sum::<usize>() != blob_bytes {
            return Err(malformed(WHAT, "blob lengths"));
        }
        let blobs = match compression {
            Compression::None => lengths.iter().map(|&n| r.bytes(n).map(<[u8]>::to_vec)).collect::<Result<Vec<_>>>()?,
            Compression::Lz4 => read_lz4_blobs(&mut r, &mut blob_sizes, &lengths, frame_size)?,
            Compression::Zstd if zstd_blobs_in_buffer1 => split(&buffer1[uncompressed1..], &lengths)?,
            Compression::Zstd => {
                let compressed = compressed_total
                    .checked_sub(compressed1 + v5.as_ref().map_or(0, |h| h.compressed2))
                    .ok_or_else(|| malformed(WHAT, "blob sizes"))?;
                split(&compress::zstd(r.bytes(compressed)?, blob_bytes, WHAT)?, &lengths)?
            }
        };
        if r.u32()? != TRAILER {
            return Err(malformed(WHAT, "blob trailer"));
        }
        blobs
    } else {
        Vec::new()
    };

    let mut ctx = Ctx { version, types: Cursor::new(&types_data), object_lengths, strings, main, aux, blobs: blobs.into_iter(), depth: 0 };
    let root_type = ctx.read_type()?;
    ctx.value(root_type, false)
}

struct V5Header {
    uncompressed1: usize,
    compressed1: usize,
    uncompressed2: usize,
    compressed2: usize,
    bytes1: usize,
    bytes2: usize,
    bytes4: usize,
    bytes8: usize,
    objects: usize,
}

fn read_buffer(r: &mut Reader, compression: Compression, len: usize, compressed: usize) -> Result<Vec<u8>> {
    match compression {
        Compression::None => Ok(r.bytes(len)?.to_vec()),
        Compression::Lz4 => compress::lz4(r.bytes(compressed)?, len, WHAT),
        Compression::Zstd => compress::zstd(r.bytes(compressed)?, len, WHAT),
    }
}

/// LZ4 blobs: each split into frames of at most `frame_size` bytes (sizes in `sizes`), chained so
/// a frame may reference earlier output, also of earlier blobs.
fn read_lz4_blobs(r: &mut Reader, sizes: &mut Cursor, lengths: &[usize], frame_size: usize) -> Result<Vec<Vec<u8>>> {
    if frame_size == 0 {
        return Err(malformed(WHAT, "LZ4 frame size 0"));
    }
    let mut history: Vec<u8> = Vec::new();
    let mut blobs = Vec::with_capacity(lengths.len());
    for &len in lengths {
        let start = history.len();
        while history.len() - start < len {
            let input = r.bytes(usize::from(sizes.u16()?))?;
            let frame = frame_size.min(len - (history.len() - start));
            let dict_start = history.len().saturating_sub(LZ4_WINDOW);
            let mut out = vec![0; frame];
            let n = lz4_flex::block::decompress_into_with_dict(input, &mut out, &history[dict_start..]).map_err(|e| malformed(WHAT, format!("LZ4 blob: {e}")))?;
            if n == 0 {
                return Err(malformed(WHAT, "empty LZ4 blob frame"));
            }
            history.extend_from_slice(&out[..n]);
        }
        blobs.push(history[start..start + len].to_vec());
    }
    Ok(blobs)
}

fn split(data: &[u8], lengths: &[usize]) -> Result<Vec<Vec<u8>>> {
    let mut off = 0;
    lengths
        .iter()
        .map(|&n| {
            let part = slice(data, off, n, WHAT)?.to_vec();
            off += n;
            Ok(part)
        })
        .collect()
}

fn read_strings(c: &mut Cursor, count: usize) -> Result<Vec<String>> {
    (0..count).map(|_| c.cstr()).collect()
}

/// One lane of values of one width.
struct Cursor {
    data: Vec<u8>,
    pos: usize,
}

impl Cursor {
    fn new(data: &[u8]) -> Self {
        Self { data: data.to_vec(), pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len()).ok_or_else(|| malformed(WHAT, "lane overrun"))?;
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn rest(&self) -> &[u8] {
        &self.data[self.pos..]
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn i32(&mut self) -> Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn cstr(&mut self) -> Result<String> {
        let rest = self.rest();
        let len = rest.iter().position(|&b| b == 0).ok_or_else(|| malformed(WHAT, "unterminated string"))?;
        let s = String::from_utf8_lossy(&rest[..len]).into_owned();
        self.pos += len + 1;
        Ok(s)
    }
}

/// The four value lanes of a buffer.
struct Lanes {
    b1: Cursor,
    b2: Cursor,
    b4: Cursor,
    b8: Cursor,
}

impl Lanes {
    /// Cuts lanes of `[count1, count2, count4, count8]` values from `buf` at `*off`, each aligned to
    /// its width; `align_empty8` aligns the end to 8 even without 8-byte values (before version 5).
    fn cut(buf: &[u8], off: &mut usize, counts: [usize; 4], align_empty8: bool) -> Result<Self> {
        let mut lane = |width: usize, count: usize| -> Result<Cursor> {
            if count == 0 {
                return Ok(Cursor::new(&[]));
            }
            *off = off.next_multiple_of(width);
            let len = count.checked_mul(width).ok_or_else(|| malformed(WHAT, "lane size"))?;
            let c = Cursor::new(slice(buf, *off, len, WHAT)?);
            *off += len;
            Ok(c)
        };
        let lanes = Self { b1: lane(1, counts[0])?, b2: lane(2, counts[1])?, b4: lane(4, counts[2])?, b8: lane(8, counts[3])? };
        if counts[3] == 0 && align_empty8 {
            *off = off.next_multiple_of(8);
        }
        Ok(lanes)
    }
}

struct Ctx {
    version: u8,
    types: Cursor,
    /// Version 5: object member counts.
    object_lengths: Option<Cursor>,
    strings: Vec<String>,
    main: Lanes,
    /// Version 5: the lanes `ARRAY_TYPE_AUXILIARY_BUFFER` elements are read from.
    aux: Option<Lanes>,
    blobs: std::vec::IntoIter<Vec<u8>>,
    depth: u32,
}

// Node types.
const NULL: u8 = 1;
const BOOLEAN: u8 = 2;
const INT64: u8 = 3;
const UINT64: u8 = 4;
const DOUBLE: u8 = 5;
const STRING: u8 = 6;
const BINARY_BLOB: u8 = 7;
const ARRAY: u8 = 8;
const OBJECT: u8 = 9;
const ARRAY_TYPED: u8 = 10;
const INT32: u8 = 11;
const UINT32: u8 = 12;
const BOOLEAN_TRUE: u8 = 13;
const BOOLEAN_FALSE: u8 = 14;
const INT64_ZERO: u8 = 15;
const INT64_ONE: u8 = 16;
const DOUBLE_ZERO: u8 = 17;
const DOUBLE_ONE: u8 = 18;
const FLOAT: u8 = 19;
const INT16: u8 = 20;
const UINT16: u8 = 21;
const INT8: u8 = 22;
const UINT8: u8 = 23;
const ARRAY_TYPE_BYTE_LENGTH: u8 = 24;
const ARRAY_TYPE_AUXILIARY_BUFFER: u8 = 25;
const UINT32_ZERO: u8 = 26;
const UINT32_ONE: u8 = 27;

impl Ctx {
    /// A type byte; a flag byte (and, from version 3, a reserved byte) may follow it.
    fn read_type(&mut self) -> Result<u8> {
        let b = self.types.u8()?;
        if b & 0x80 != 0 {
            self.types.u8()?;
        }
        if self.version >= 3 {
            if b & 0x40 != 0 {
                self.types.u8()?;
            }
            Ok(b & 0x3F)
        } else {
            Ok(b & 0x7F)
        }
    }

    fn string(&mut self) -> Result<String> {
        let id = self.main.b4.i32()?;
        Ok(usize::try_from(id).ok().and_then(|i| self.strings.get(i)).cloned().unwrap_or_default())
    }

    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.main.b4.i32()?).map_err(|_| malformed(WHAT, "negative length"))
    }

    /// A value of type `ty`; numbers come from the auxiliary lanes when `aux` is set.
    fn value(&mut self, ty: u8, aux: bool) -> Result<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(malformed(WHAT, "nested too deep"));
        }
        let v = self.value_inner(ty, aux);
        self.depth -= 1;
        v
    }

    fn value_inner(&mut self, ty: u8, aux: bool) -> Result<Value> {
        let lane = match &mut self.aux {
            Some(a) if aux => a,
            _ => &mut self.main,
        };
        Ok(match ty {
            NULL => Value::Null,
            BOOLEAN_TRUE => Value::Bool(true),
            BOOLEAN_FALSE => Value::Bool(false),
            INT64_ZERO => Value::Int(0),
            INT64_ONE => Value::Int(1),
            DOUBLE_ZERO => Value::Float(0.0),
            DOUBLE_ONE => Value::Float(1.0),
            UINT32_ZERO => Value::UInt(0),
            UINT32_ONE => Value::UInt(1),
            BOOLEAN => Value::Bool(lane.b1.u8()? != 0),
            INT8 => Value::Int(i64::from(i8::from_le_bytes(lane.b1.array()?))),
            UINT8 => Value::UInt(u64::from(lane.b1.u8()?)),
            INT16 => Value::Int(i64::from(i16::from_le_bytes(lane.b2.array()?))),
            UINT16 => Value::UInt(u64::from(u16::from_le_bytes(lane.b2.array()?))),
            INT32 => Value::Int(i64::from(i32::from_le_bytes(lane.b4.array()?))),
            UINT32 => Value::UInt(u64::from(u32::from_le_bytes(lane.b4.array()?))),
            FLOAT => Value::Float(f64::from(f32::from_le_bytes(lane.b4.array()?))),
            INT64 => Value::Int(i64::from_le_bytes(lane.b8.array()?)),
            UINT64 => Value::UInt(u64::from_le_bytes(lane.b8.array()?)),
            DOUBLE => Value::Float(f64::from_le_bytes(lane.b8.array()?)),
            STRING => Value::String(self.string()?),
            BINARY_BLOB => Value::Blob(self.blobs.next().ok_or_else(|| malformed(WHAT, "missing binary blob"))?),
            ARRAY => {
                let len = self.count()?;
                let mut out = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    let t = self.read_type()?;
                    out.push(self.value(t, false)?);
                }
                Value::Array(out)
            }
            ARRAY_TYPED | ARRAY_TYPE_BYTE_LENGTH | ARRAY_TYPE_AUXILIARY_BUFFER => {
                let len = if ty == ARRAY_TYPED { self.count()? } else { usize::from(self.main.b1.u8()?) };
                let element = self.read_type()?;
                let in_aux = ty == ARRAY_TYPE_AUXILIARY_BUFFER;
                let mut out = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    out.push(self.value(element, in_aux)?);
                }
                Value::Array(out)
            }
            OBJECT => {
                let len = match &mut self.object_lengths {
                    Some(c) => usize::try_from(c.i32()?).map_err(|_| malformed(WHAT, "negative object length"))?,
                    None => self.count()?,
                };
                let mut members = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    let t = self.read_type()?;
                    let name = self.string()?;
                    members.push((name, self.value(t, false)?));
                }
                Value::Object(members)
            }
            other => return Err(malformed(WHAT, format!("node type {other}"))),
        })
    }
}
