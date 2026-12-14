//! Build referenceable USD models, material libraries and instanced layouts.
//! Model inputs are Z-up in the declared unit. Published coordinates are metres.
#![doc = include_str!("../README.md")]

mod asset;
mod files;
pub mod fixtures;
mod layout;
mod model;
pub mod reference;
mod text;

pub use anyhow::Result;
pub use asset::{Asset, Manifest, ModelInfo, Selections};
pub use files::Artifact;
pub use layout::{Catalog, Layout, Placement};
pub use model::{Anchor, ExportProfile, Model, Origin, Surface};
pub use sculta_core::usd::{texture_from_bytes, Channel, TextureMap};
pub use sculta_core::{
    instancing::Trs, math::Vec3, mesh::Texture, Material, PolyMesh, Scene, Unit,
};
