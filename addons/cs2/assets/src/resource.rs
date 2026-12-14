//! The Source 2 resource container (`*.vmdl_c`, `*.vtex_c`, `*.vmat_c`, …): a header and a
//! table of tagged blocks.

use crate::error::{Reader, Result, malformed};

const HEADER_VERSION: u16 = 12;

#[derive(Debug, Clone, Copy)]
pub struct Block {
    pub tag: [u8; 4],
    pub offset: usize,
    pub size: usize,
}

pub struct Resource {
    data: Vec<u8>,
    /// The resource type's own version.
    pub version: u16,
    pub blocks: Vec<Block>,
}

impl Resource {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        let mut r = Reader::new(&data, "resource");
        let _file_size = r.u32()?;
        let header_version = r.u16()?;
        if header_version != HEADER_VERSION {
            return Err(malformed("resource", format!("header version {header_version}")));
        }
        let version = r.u16()?;
        let table = 8 + r.u32()? as usize;
        let count = r.u32()?;
        r.seek(table)?;
        let mut blocks = Vec::new();
        for _ in 0..count {
            let tag: [u8; 4] = r.bytes(4)?.try_into().map_err(|_| malformed("resource", "block tag"))?;
            let at = r.pos();
            let offset = at + r.u32()? as usize;
            let size = r.u32()? as usize;
            if offset.checked_add(size).is_none_or(|end| end > data.len()) {
                return Err(malformed("resource", format!("block {} past the end", String::from_utf8_lossy(&tag))));
            }
            blocks.push(Block { tag, offset, size });
        }
        Ok(Self { data, version, blocks })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn block_data(&self, block: &Block) -> &[u8] {
        &self.data[block.offset..block.offset + block.size]
    }

    /// The first block tagged `tag`.
    pub fn find(&self, tag: &[u8; 4]) -> Option<&Block> {
        self.blocks.iter().find(|b| &b.tag == tag)
    }

    pub fn data(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        self.find(tag).map(|b| self.block_data(b))
    }

    /// The resources it refers to (`RERL`), by path (`maps/prefabs/…/x.vmap`, `….vmat`); none
    /// without the block.
    pub fn references(&self) -> Result<Vec<String>> {
        let Some(block) = self.find(b"RERL") else { return Ok(Vec::new()) };
        let mut r = Reader::new(self.block_data(block), "resource references");
        let table = r.u32()? as usize;
        let count = r.u32()?;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            // Each: the path's hash (8 bytes), then the path's offset from that field (8).
            let field = table + i * 16 + 8;
            r.seek(field)?;
            let offset = r.u32()? as usize;
            r.seek(field + offset)?;
            out.push(r.cstr()?);
        }
        Ok(out)
    }
}
