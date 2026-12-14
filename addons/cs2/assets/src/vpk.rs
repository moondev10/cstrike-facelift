//! VPK packages (`pak01_dir.vpk` and its `pak01_NNN.vpk` archives): the directory tree read
//! once, files read on demand; a package may have another searched after it for what it lacks,
//! as the game's search path has `core` after `csgo`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Error, Reader, Result, malformed};

const SIGNATURE: u32 = 0x55AA_1234;
/// Archive index of data stored in the directory file itself.
const IN_DIRECTORY: u16 = 0x7FFF;

struct Entry {
    archive: u16,
    offset: u32,
    length: u32,
    preload: Vec<u8>,
}

pub struct Vpk {
    dir_path: PathBuf,
    /// Lower-case `dir/name.ext` paths.
    entries: HashMap<String, Entry>,
    /// Where data stored in the directory file starts (header plus tree).
    data_offset: u64,
    /// Searched after it, in order, for what it lacks (the game's main package after a
    /// map's: shared, not read again).
    after: Vec<Arc<Vpk>>,
}

impl Vpk {
    pub fn open(dir_path: &Path) -> Result<Self> {
        let data = std::fs::read(dir_path).map_err(|source| Error::Io { path: dir_path.to_owned(), source })?;
        let mut r = Reader::new(&data, "VPK directory");
        let (signature, version, tree_size) = (r.u32()?, r.u32()?, r.u32()?);
        if signature != SIGNATURE {
            return Err(malformed("VPK directory", format!("signature {signature:#x}")));
        }
        let header_len = match version {
            1 => 12,
            2 => 28,
            v => return Err(malformed("VPK directory", format!("version {v}"))),
        };
        r.seek(header_len)?;
        let mut entries = HashMap::new();
        loop {
            let ext = r.cstr()?;
            if ext.is_empty() {
                break;
            }
            loop {
                let dir = r.cstr()?;
                if dir.is_empty() {
                    break;
                }
                loop {
                    let name = r.cstr()?;
                    if name.is_empty() {
                        break;
                    }
                    let _crc = r.u32()?;
                    let preload_len = r.u16()?;
                    let (archive, offset, length, _terminator) = (r.u16()?, r.u32()?, r.u32()?, r.u16()?);
                    let preload = r.bytes(usize::from(preload_len))?.to_vec();
                    let file = if ext == " " { name } else { format!("{name}.{ext}") };
                    let path = if dir == " " { file } else { format!("{dir}/{file}") };
                    entries.insert(path.to_ascii_lowercase(), Entry { archive, offset, length, preload });
                }
            }
        }
        Ok(Self { dir_path: dir_path.to_owned(), entries, data_offset: header_len as u64 + u64::from(tree_size), after: Vec::new() })
    }

    /// It with `next` searched after it for what it lacks (after any searched already).
    pub fn then(mut self, next: impl Into<Arc<Vpk>>) -> Self {
        self.after.push(next.into());
        self
    }

    pub fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(&key(path)) || self.after.iter().any(|t| t.contains(path))
    }

    /// Every file path in the package and those searched after it, once each (lower case,
    /// `/`-separated).
    pub fn paths(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        let after = self.after.iter().enumerate().flat_map(move |(i, t)| t.paths().filter(move |p| !self.entries.contains_key(*p) && !self.after[..i].iter().any(|before| before.contains(p))));
        Box::new(self.entries.keys().map(String::as_str).chain(after))
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.read_prefix(path, usize::MAX)
    }

    /// The first `max` bytes of `path` (all of it when shorter).
    pub fn read_prefix(&self, path: &str, max: usize) -> Result<Vec<u8>> {
        let Some(entry) = self.entries.get(&key(path)) else {
            return match self.after.iter().find(|after| after.contains(path)) {
                Some(after) => after.read_prefix(path, max),
                None => Err(Error::NotFound(path.to_owned())),
            };
        };
        let (archive_path, offset) = if entry.archive == IN_DIRECTORY {
            (self.dir_path.clone(), self.data_offset + u64::from(entry.offset))
        } else {
            (self.archive_path(entry.archive), u64::from(entry.offset))
        };
        let mut out = entry.preload.clone();
        out.truncate(max);
        let length = (entry.length as usize).min(max - out.len());
        if length > 0 {
            let io = |source| Error::Io { path: archive_path.clone(), source };
            let mut file = File::open(&archive_path).map_err(io)?;
            file.seek(SeekFrom::Start(offset)).map_err(io)?;
            let start = out.len();
            out.resize(start + length, 0);
            file.read_exact(&mut out[start..]).map_err(io)?;
        }
        Ok(out)
    }

    /// `len` bytes of `path` from `offset` (fewer at its end): a part of a large file, without
    /// the rest of it.
    pub fn read_range(&self, path: &str, offset: usize, len: usize) -> Result<Vec<u8>> {
        let Some(entry) = self.entries.get(&key(path)) else {
            return match self.after.iter().find(|after| after.contains(path)) {
                Some(after) => after.read_range(path, offset, len),
                None => Err(Error::NotFound(path.to_owned())),
            };
        };
        let preload = entry.preload.len();
        let mut out: Vec<u8> = entry.preload.iter().skip(offset).take(len).copied().collect();
        // What is left of the range lies in the archive, from where the preload ends.
        let from = offset.max(preload) - preload;
        let length = (entry.length as usize).saturating_sub(from).min(len - out.len());
        if length > 0 {
            let (archive_path, start) = if entry.archive == IN_DIRECTORY {
                (self.dir_path.clone(), self.data_offset + u64::from(entry.offset))
            } else {
                (self.archive_path(entry.archive), u64::from(entry.offset))
            };
            let io = |source| Error::Io { path: archive_path.clone(), source };
            let mut file = File::open(&archive_path).map_err(io)?;
            file.seek(SeekFrom::Start(start + from as u64)).map_err(io)?;
            let at = out.len();
            out.resize(at + length, 0);
            file.read_exact(&mut out[at..]).map_err(io)?;
        }
        Ok(out)
    }

    /// `pak01_dir.vpk` → `pak01_NNN.vpk`.
    fn archive_path(&self, index: u16) -> PathBuf {
        let name = self.dir_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = name.strip_suffix("_dir.vpk").unwrap_or(&name);
        self.dir_path.with_file_name(format!("{stem}_{index:03}.vpk"))
    }
}

fn key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 1 package of `files` (`dir/name.ext`, preloaded bytes, bytes after the tree)
    /// written where the tests' files go, opened.
    fn package(name: &str, files: &[(&str, &[u8], &[u8])]) -> Vpk {
        let mut tree: Vec<u8> = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for (path, preload, rest) in files {
            let (dir, file) = path.rsplit_once('/').unwrap();
            let (stem, ext) = file.rsplit_once('.').unwrap();
            for part in [ext, dir, stem] {
                tree.extend(part.as_bytes());
                tree.push(0);
            }
            tree.extend(0u32.to_le_bytes());
            tree.extend((preload.len() as u16).to_le_bytes());
            tree.extend(IN_DIRECTORY.to_le_bytes());
            tree.extend((data.len() as u32).to_le_bytes());
            tree.extend((rest.len() as u32).to_le_bytes());
            tree.extend(0xFFFFu16.to_le_bytes());
            tree.extend(*preload);
            // The file's names, its directory's, its extension's end.
            tree.extend([0, 0]);
            data.extend(*rest);
        }
        tree.push(0);
        let mut bytes = Vec::new();
        for word in [SIGNATURE, 1, tree.len() as u32] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(tree);
        bytes.extend(data);
        let path = std::env::temp_dir().join(format!("cs2_assets_vpk_test_{}_{name}_dir.vpk", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Vpk::open(&path).unwrap()
    }

    fn remove(vpk: &Vpk) {
        let _ = std::fs::remove_file(&vpk.dir_path);
    }

    #[test]
    fn a_file_comes_from_the_first_package_that_has_it_in_the_order_added() {
        let main = Arc::new(package("main", &[("a/both.txt", b"main", b""), ("a/main.txt", b"only main", b"")]));
        let map = package("map", &[("a/both.txt", b"map", b"")]).then(Arc::clone(&main));
        let map = map.then(package("prefab", &[("a/main.txt", b"prefab", b""), ("a/prefab.txt", b"only prefab", b"")]));
        // The map's own before the game's; the game's (shared, searched first) before the
        // prefab's added after it; the prefab's for what neither has.
        assert_eq!(map.read("a/both.txt").unwrap(), b"map");
        assert_eq!(map.read("A\\Main.TXT").unwrap(), b"only main");
        assert_eq!(map.read("a/prefab.txt").unwrap(), b"only prefab");
        assert!(matches!(map.read("a/none.txt"), Err(Error::NotFound(_))));
        // Each path once, whichever packages have it; the shared package is as it was.
        let mut paths: Vec<&str> = map.paths().collect();
        paths.sort_unstable();
        assert_eq!(paths, ["a/both.txt", "a/main.txt", "a/prefab.txt"]);
        assert_eq!(main.read("a/both.txt").unwrap(), b"main");
        for vpk in [&map, &*main].into_iter().chain(map.after.iter().map(|a| &**a)) {
            remove(vpk);
        }
    }

    #[test]
    fn a_range_of_a_file_spans_its_preloaded_bytes_and_the_rest() {
        let vpk = package("range", &[("a/first.bin", b"", b"xxxx"), ("a/file.bin", b"0123", b"456789")]);
        let range = |offset, len| vpk.read_range("a/file.bin", offset, len).unwrap();
        assert_eq!(range(0, 10), b"0123456789");
        assert_eq!(range(2, 5), b"23456");
        assert_eq!(range(4, 3), b"456");
        assert_eq!(range(7, 2), b"78");
        // Past its end: what there is.
        assert_eq!(range(8, 100), b"89");
        assert_eq!(range(10, 4), b"");
        assert_eq!(vpk.read_prefix("a/file.bin", 6).unwrap(), b"012345");
        remove(&vpk);
    }
}
