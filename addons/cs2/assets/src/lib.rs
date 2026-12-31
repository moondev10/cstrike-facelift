//! Counter-Strike 2's installed files, read in place: the VPK archives, Source 2 resources
//! (`*_c`), their binary KeyValues3 blocks, meshes, textures, materials, skeletons and
//! animation clips. Nothing is copied out of the game.

pub mod anim;
pub mod cloth;
pub mod compmat;
mod compress;
pub mod constraint;
pub mod embedded;
mod error;
pub mod install;
pub mod items;
pub mod keyvalues;
pub mod kv3;
pub mod material;
pub mod mesh;
pub mod meshopt;
pub mod nmgraph;
pub mod resource;
pub mod sound;
pub mod snapshot;
pub mod spirv;
pub mod store;
pub mod texture;
pub mod uifont;
pub mod vcs;
pub mod vfxeval;
pub mod video;
pub mod vpk;

pub use anim::{BoneMaskDefinition, Clip, ClipAttribute, ClipEvent, ClipParticle, ClipSound, Skeleton, SyncEvent, Transform, clip_particles};
pub use error::{Error, Result};
pub use material::Material;
pub use mesh::Model;
pub use resource::Resource;
pub use store::package;
pub use texture::Texture;
pub use vpk::Vpk;

/// A compiled resource by its source name (`….vmdl`) or compiled name (`….vmdl_c`).
pub fn read_resource(vpk: &Vpk, path: &str) -> Result<Resource> {
    let compiled = if path.ends_with("_c") { path.to_owned() } else { format!("{path}_c") };
    Resource::parse(vpk.read(&compiled)?)
}
