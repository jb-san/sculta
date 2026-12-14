//! Static USD interchange. Geometry lives in model units on export and metres on import.
mod asset;
mod read;
mod texture;
mod write;

pub use crate::import::is_usd_extension as is_usd;
pub use asset::UsdAsset;
pub use read::{read_usd_parts, read_usd_parts_file};
pub use texture::{project_uvs, Channel, TextureMap};
pub(crate) use write::write_scene;
pub use write::{mesh_asset, write_usd_bytes};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) fn assembly_path(path: &std::path::Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with(".assembly"))
}
