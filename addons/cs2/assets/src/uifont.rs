//! Panorama's `.uifont` packages (`panorama/fonts/stratum2.uifont`): its own fonts, encrypted.
//!
//! A package is a `CUIFontFilePackagePB` (`uifontfile_format.proto`, kept in the text library):
//! a version and `CUIEncryptedFontFilePB`s. Each decrypts as `CCrypto::SymmetricDecrypt` does
//! (AES-256: the first block is the ECB-encrypted IV, the rest CBC with PKCS#7 padding) into a
//! `CUIFontFilePB`: the font's file name and its OpenType data. The key is not part of this
//! code: it is read from the installed text library, where the loader passes it to the AES key
//! schedule (`mov edx, 256` / `lea rcx, key`), and a candidate counts once it decrypts the
//! package's first font.

use aes::Aes256;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};

use crate::error::{Error, Result, malformed};

const WHAT: &str = "uifont";
const BLOCK: usize = 16;

/// One font of a package.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFile {
    /// `stratum2-bold.otf`.
    pub name: String,
    /// The OpenType (or TrueType) file.
    pub data: Vec<u8>,
}

/// The fonts of the installed game's `name` package (`stratum2.uifont`), with the key from its
/// installed text library.
pub fn load_installed(name: &str) -> Result<Vec<FontFile>> {
    let fonts = crate::install::panorama_fonts().ok_or_else(|| Error::NotFound("Panorama's fonts (game/csgo/panorama/fonts)".to_owned()))?;
    let library = crate::install::panorama_text_library().ok_or_else(|| Error::NotFound("Panorama's text library (panorama_text_pango.dll)".to_owned()))?;
    let read = |path: std::path::PathBuf| std::fs::read(&path).map_err(|source| Error::Io { path, source });
    decrypt_package(&read(fonts.join(name))?, &read(library)?)
}

/// Every font of `package`, with the key found in `library` (a PE image).
pub fn decrypt_package(package: &[u8], library: &[u8]) -> Result<Vec<FontFile>> {
    let entries = encrypted_entries(package)?;
    let first = entries.first().ok_or_else(|| malformed(WHAT, "no fonts in the package"))?;
    let key = key_candidates(library)?
        .into_iter()
        .find(|key| decrypt_entry(first, key).is_ok())
        .ok_or_else(|| Error::Unsupported("uifont: no key in the text library decrypts the package".to_owned()))?;
    entries.iter().map(|e| decrypt_entry(e, &key)).collect()
}

/// `CUIFontFilePackagePB.encrypted_font_files[].encrypted_contents`.
fn encrypted_entries(package: &[u8]) -> Result<Vec<&[u8]>> {
    let mut out = Vec::new();
    for field in Fields::new(package) {
        if let (2, Field::Bytes(file)) = field? {
            for inner in Fields::new(file) {
                if let (1, Field::Bytes(contents)) = inner? {
                    out.push(contents);
                }
            }
        }
    }
    Ok(out)
}

/// One `CUIEncryptedFontFilePB.encrypted_contents` decrypted and read as a `CUIFontFilePB`.
fn decrypt_entry(contents: &[u8], key: &[u8; 32]) -> Result<FontFile> {
    if contents.len() < 2 * BLOCK || !contents.len().is_multiple_of(BLOCK) {
        return Err(malformed(WHAT, format!("{} encrypted bytes", contents.len())));
    }
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut iv = GenericArray::clone_from_slice(&contents[..BLOCK]);
    cipher.decrypt_block(&mut iv);
    let mut prev = iv;
    let mut plain = Vec::with_capacity(contents.len() - BLOCK);
    for chunk in contents[BLOCK..].chunks_exact(BLOCK) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        plain.extend(block.iter().zip(prev.iter()).map(|(b, p)| b ^ p));
        prev = GenericArray::clone_from_slice(chunk);
    }
    let pad = usize::from(*plain.last().unwrap_or(&0));
    if pad == 0 || pad > BLOCK || plain[plain.len() - pad..].iter().any(|&b| usize::from(b) != pad) {
        return Err(malformed(WHAT, "bad padding (wrong key)"));
    }
    plain.truncate(plain.len() - pad);
    let (mut name, mut data) = (None, None);
    for field in Fields::new(&plain) {
        match field? {
            (1, Field::Bytes(b)) => name = Some(String::from_utf8_lossy(b).into_owned()),
            (2, Field::Bytes(b)) => data = Some(b.to_vec()),
            _ => {}
        }
    }
    let (Some(name), Some(data)) = (name, data) else { return Err(malformed(WHAT, "a font without its name or data")) };
    if !(data.starts_with(b"OTTO") || data.starts_with(&[0, 1, 0, 0]) || data.starts_with(b"true")) {
        return Err(malformed(WHAT, format!("{name}: not an OpenType font")));
    }
    Ok(FontFile { name, data })
}

/// The 32 bytes each `mov edx, 256` / `lea rcx, [rip + key]` of the library's code points at.
fn key_candidates(library: &[u8]) -> Result<Vec<[u8; 32]>> {
    let sections = sections(library)?;
    let mut out = Vec::new();
    for s in sections.iter().filter(|s| s.executable) {
        let code = s.data(library);
        for at in pattern_targets(code, s.rva) {
            if let Some(key) = sections.iter().find_map(|t| t.read(library, at, 32)) {
                let mut k = [0; 32];
                k.copy_from_slice(key);
                out.push(k);
            }
        }
    }
    Ok(out)
}

/// The RIP-relative targets of `mov edx, 0x100` followed by `lea rcx, [rip + disp32]` in `code`
/// (loaded at `rva`).
fn pattern_targets(code: &[u8], rva: u32) -> Vec<u32> {
    const PATTERN: [u8; 8] = [0xBA, 0x00, 0x01, 0x00, 0x00, 0x48, 0x8D, 0x0D];
    const DISP: usize = PATTERN.len();
    code.windows(DISP + 4)
        .enumerate()
        .filter(|(_, w)| w[..DISP] == PATTERN)
        .map(|(i, w)| {
            let disp = i32::from_le_bytes([w[DISP], w[DISP + 1], w[DISP + 2], w[DISP + 3]]);
            let next = rva.wrapping_add((i + DISP + 4) as u32);
            next.wrapping_add_signed(disp)
        })
        .collect()
}

/// The PE headers' fields read (byte offsets): the DOS header's `e_lfanew`; from the `PE\0\0`
/// signature, `NumberOfSections` and `SizeOfOptionalHeader`, the optional header; a section
/// header's size and fields.
mod pe {
    pub const E_LFANEW: usize = 0x3C;
    pub const NUMBER_OF_SECTIONS: usize = 6;
    pub const SIZE_OF_OPTIONAL_HEADER: usize = 20;
    pub const OPTIONAL_HEADER: usize = 24;
    pub const SECTION_HEADER: usize = 40;
    pub const VIRTUAL_SIZE: usize = 8;
    pub const VIRTUAL_ADDRESS: usize = 12;
    pub const SIZE_OF_RAW_DATA: usize = 16;
    pub const POINTER_TO_RAW_DATA: usize = 20;
    pub const CHARACTERISTICS: usize = 36;
    /// `IMAGE_SCN_MEM_EXECUTE`.
    pub const MEM_EXECUTE: u32 = 0x2000_0000;
}

/// A PE section: where it loads and where it is in the file.
struct Section {
    rva: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
    executable: bool,
}

impl Section {
    fn data<'a>(&self, image: &'a [u8]) -> &'a [u8] {
        let start = self.raw_offset as usize;
        image.get(start..start.saturating_add(self.raw_size as usize).min(image.len())).unwrap_or_default()
    }

    /// `len` bytes at `rva` when this section holds them in the file.
    fn read<'a>(&self, image: &'a [u8], rva: u32, len: usize) -> Option<&'a [u8]> {
        let offset = rva.checked_sub(self.rva).filter(|&o| (o as usize) + len <= self.virtual_size.min(self.raw_size) as usize)?;
        let start = (self.raw_offset + offset) as usize;
        image.get(start..start + len)
    }
}

/// The section table of a PE image.
fn sections(image: &[u8]) -> Result<Vec<Section>> {
    let u16_at = |o: usize| image.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| image.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let bad = || malformed(WHAT, "the text library is not a PE image");
    if !image.starts_with(b"MZ") {
        return Err(bad());
    }
    let at = u32_at(pe::E_LFANEW).ok_or_else(bad)? as usize;
    if image.get(at..at + 4) != Some(b"PE\0\0") {
        return Err(bad());
    }
    let count = usize::from(u16_at(at + pe::NUMBER_OF_SECTIONS).ok_or_else(bad)?);
    let optional = usize::from(u16_at(at + pe::SIZE_OF_OPTIONAL_HEADER).ok_or_else(bad)?);
    let table = at + pe::OPTIONAL_HEADER + optional;
    (0..count)
        .map(|i| {
            let h = table + i * pe::SECTION_HEADER;
            Ok(Section {
                virtual_size: u32_at(h + pe::VIRTUAL_SIZE).ok_or_else(bad)?,
                rva: u32_at(h + pe::VIRTUAL_ADDRESS).ok_or_else(bad)?,
                raw_size: u32_at(h + pe::SIZE_OF_RAW_DATA).ok_or_else(bad)?,
                raw_offset: u32_at(h + pe::POINTER_TO_RAW_DATA).ok_or_else(bad)?,
                executable: u32_at(h + pe::CHARACTERISTICS).ok_or_else(bad)? & pe::MEM_EXECUTE != 0,
            })
        })
        .collect()
}

/// A protobuf field's value (the wire types a package uses).
enum Field<'a> {
    Varint,
    Bytes(&'a [u8]),
}

/// The fields of a protobuf message, in order.
struct Fields<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Fields<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn varint(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.data.get(self.pos).ok_or_else(|| malformed(WHAT, "truncated varint"))?;
            self.pos += 1;
            value |= u64::from(b & 0x7F) << shift;
            if b < 0x80 {
                return Ok(value);
            }
        }
        Err(malformed(WHAT, "varint too long"))
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u64, Field<'a>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.data.len() {
            return None;
        }
        let field = (|| {
            let key = self.varint()?;
            let value = match key & 7 {
                0 => {
                    self.varint()?;
                    Field::Varint
                }
                2 => {
                    let len = usize::try_from(self.varint()?).map_err(|_| malformed(WHAT, "length"))?;
                    let end = self.pos.checked_add(len).filter(|&e| e <= self.data.len()).ok_or_else(|| malformed(WHAT, "field past the end"))?;
                    let bytes = &self.data[self.pos..end];
                    self.pos = end;
                    Field::Bytes(bytes)
                }
                t => return Err(malformed(WHAT, format!("wire type {t}"))),
            };
            Ok((key >> 3, value))
        })();
        if field.is_err() {
            self.pos = self.data.len();
        }
        Some(field)
    }
}

#[cfg(test)]
mod tests {
    use aes::cipher::BlockEncrypt;

    use super::*;

    fn bytes_field(number: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![(number << 3) | 2];
        let mut len = data.len();
        loop {
            let b = (len & 0x7F) as u8;
            len >>= 7;
            out.push(if len > 0 { b | 0x80 } else { b });
            if len == 0 {
                break;
            }
        }
        out.extend_from_slice(data);
        out
    }

    /// `CCrypto::SymmetricEncrypt` with a fixed IV.
    fn encrypt(plain: &[u8], key: &[u8; 32], iv: [u8; 16]) -> Vec<u8> {
        let cipher = Aes256::new(GenericArray::from_slice(key));
        let pad = BLOCK - plain.len() % BLOCK;
        let mut data = plain.to_vec();
        data.extend(std::iter::repeat_n(pad as u8, pad));
        let mut head = GenericArray::clone_from_slice(&iv);
        cipher.encrypt_block(&mut head);
        let mut out = head.to_vec();
        let mut prev = iv;
        for chunk in data.chunks_exact(BLOCK) {
            let mut block = GenericArray::clone_from_slice(chunk);
            block.iter_mut().zip(prev).for_each(|(b, p)| *b ^= p);
            cipher.encrypt_block(&mut block);
            prev.copy_from_slice(&block);
            out.extend_from_slice(&block);
        }
        out
    }

    #[test]
    fn a_package_decrypts_into_named_opentype_fonts_with_the_right_key_only() {
        let key = [7u8; 32];
        let font = [bytes_field(1, b"stratum2-bold.otf"), bytes_field(2, b"OTTO font tables")].concat();
        let entry = bytes_field(1, &encrypt(&font, &key, [3; 16]));
        let package = [vec![0x08, 0x01], bytes_field(2, &entry)].concat();
        let contents = encrypted_entries(&package).expect("entries");
        let file = decrypt_entry(contents[0], &key).expect("decrypts");
        assert_eq!(file, FontFile { name: "stratum2-bold.otf".into(), data: b"OTTO font tables".to_vec() });
        assert!(decrypt_entry(contents[0], &[8; 32]).is_err(), "another key fails its padding or font check");
    }

    #[test]
    fn the_key_is_the_target_of_the_key_schedule_call() {
        // nop; mov edx, 256; lea rcx, [rip + 0x10]; at rva 0x1000: the target is 0x1000 + 13 + 0x10.
        let code = [0x90, 0xBA, 0x00, 0x01, 0x00, 0x00, 0x48, 0x8D, 0x0D, 0x10, 0x00, 0x00, 0x00];
        assert_eq!(pattern_targets(&code, 0x1000), [0x1000 + 13 + 0x10]);
    }
}
