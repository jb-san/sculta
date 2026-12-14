//! Preview Surface textures. The unlit convention follows scene-lab's
//! portal_asset.rs and viewer/scene/materials.rs (see SCENE-LAB-LICENSE).
use crate::{mesh::Texture, Material, PolyMesh, Scene};
use std::{io::Read, path::Path, sync::Arc};

const MAX_IMAGE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Channel {
    Diffuse,
    Emissive,
    Metallic,
    Roughness,
    Normal,
    Opacity,
    Occlusion,
}

impl Channel {
    pub(super) const ALL: [Self; 7] = [
        Self::Diffuse,
        Self::Emissive,
        Self::Metallic,
        Self::Roughness,
        Self::Normal,
        Self::Opacity,
        Self::Occlusion,
    ];
    pub(super) fn input(self) -> (&'static str, &'static str) {
        match self {
            Self::Diffuse => ("diffuseColor", "color3f"),
            Self::Emissive => ("emissiveColor", "color3f"),
            Self::Metallic => ("metallic", "float"),
            Self::Roughness => ("roughness", "float"),
            Self::Normal => ("normal", "normal3f"),
            Self::Opacity => ("opacity", "float"),
            Self::Occlusion => ("occlusion", "float"),
        }
    }
}

/// One UsdUVTexture connected to the mesh's primary UV set. The output
/// selects rgb or a component of a packed image (r, g, b, a).
#[derive(Clone, Debug, PartialEq)]
pub struct TextureMap {
    pub image: Texture,
    pub output: String,
    pub scale: [f32; 4],
    pub bias: [f32; 4],
    pub color_space: String,
    pub wrap_s: String,
    pub wrap_t: String,
    pub filter: String,
}

fn wrap(mode: u16) -> &'static str {
    match mode {
        33071 => "clamp",
        33648 => "mirror",
        _ => "repeat",
    }
}

impl TextureMap {
    pub fn new(image: Texture, channel: Channel) -> Self {
        let [mag, min, s, t] = image.sampler;
        let normal = channel == Channel::Normal;
        Self {
            image,
            output: if channel.input().1 == "float" {
                "r"
            } else {
                "rgb"
            }
            .into(),
            scale: if normal { [2., 2., 2., 1.] } else { [1.; 4] },
            bias: if normal { [-1., -1., -1., 0.] } else { [0.; 4] },
            color_space: if matches!(channel, Channel::Diffuse | Channel::Emissive) {
                "sRGB"
            } else {
                "raw"
            }
            .into(),
            wrap_s: wrap(s).into(),
            wrap_t: wrap(t).into(),
            filter: if mag == 9728 || (mag == 0 && matches!(min, 9728 | 9984 | 9986)) {
                "nearest"
            } else {
                "linear"
            }
            .into(),
        }
    }

    pub(super) fn validate(&self, channel: Channel) -> Result<(), String> {
        if !matches!(self.color_space.as_str(), "sRGB" | "raw" | "auto")
            || !matches!(self.filter.as_str(), "nearest" | "linear")
            || [&self.wrap_s, &self.wrap_t].iter().any(|w| {
                !matches!(
                    w.as_str(),
                    "repeat" | "clamp" | "mirror" | "black" | "useMetadata"
                )
            })
            || !self.scale.iter().chain(&self.bias).all(|x| x.is_finite())
            || if channel.input().1 == "float" {
                !matches!(self.output.as_str(), "r" | "g" | "b" | "a")
            } else {
                self.output != "rgb"
            }
        {
            return Err(format!(
                "invalid USD texture settings for {}",
                channel.input().0
            ));
        }
        Ok(())
    }

    /// Retain the graph for USD and expose color images to GLB export as well.
    pub fn apply(mut self, material: &mut Material, channel: Channel) -> Result<(), String> {
        self.validate(channel)?;
        let filter = if self.filter == "nearest" { 9728 } else { 9729 };
        let sampler = |s: &str| match s {
            "clamp" | "black" => 33071,
            "mirror" => 33648,
            _ => 10497,
        };
        self.image.sampler = [filter, filter, sampler(&self.wrap_s), sampler(&self.wrap_t)];
        match channel {
            Channel::Diffuse => material.base_color_tex = Some(self.image.clone()),
            Channel::Emissive => material.emissive_tex = Some(self.image.clone()),
            _ => {}
        }
        material.usd_maps.insert(channel, self);
        Ok(())
    }
}

/// Validate an attached PNG or JPEG and construct a texture with clamp sampling.
pub fn image(name: &str, data: Arc<[u8]>) -> Result<Texture, String> {
    if data.len() > MAX_IMAGE {
        return Err(format!("texture '{name}' exceeds 8 MiB"));
    }
    let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.ends_with(b"IEND\xaeB\x60\x82") {
        "image/png"
    } else if data.starts_with(&[255, 216, 255]) && data.ends_with(&[255, 217]) {
        "image/jpeg"
    } else {
        return Err(format!("texture '{name}' must be a complete PNG or JPEG"));
    };
    let size = imagesize::blob_size(&data).map_err(|e| format!("invalid texture '{name}': {e}"))?;
    if size.width == 0
        || size.height == 0
        || size.width.saturating_mul(size.height) > 64 * 1024 * 1024
    {
        return Err(format!(
            "invalid or oversized texture dimensions for '{name}'"
        ));
    }
    Ok(Texture {
        name: Path::new(name)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        mime,
        data,
        sampler: [9729, 9729, 33071, 33071],
    })
}

impl Scene {
    /// Read a PNG/JPEG under the same file access policy as load(), including uploaded assets.
    pub fn load_texture(&self, name: &str) -> Result<Texture, String> {
        let bytes = if let Some(data) = self.assets.get(name) {
            if data.len() > MAX_IMAGE {
                return Err(format!("texture '{name}' exceeds 8 MiB"));
            }
            Arc::from(data.as_slice())
        } else {
            let path = self.resolve_import_path(name)?;
            let mut data = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(MAX_IMAGE as u64 + 1).read_to_end(&mut data))
                .map_err(|e| format!("read texture '{name}': {e}"))?;
            data.into()
        };
        image(name, bytes)
    }
}

/// Fill missing UVs by dominant face axis, or explicitly project a reference
/// image from a named orthographic view. Only the selected faces are touched.
pub fn project_uvs(mesh: &mut PolyMesh, faces: &[usize], view: &str) -> Result<(), String> {
    if !matches!(
        view,
        "auto" | "box" | "front" | "back" | "top" | "bottom" | "left" | "right" | "uv"
    ) {
        return Err(format!("unknown texture projection '{view}'"));
    }
    let bounds = mesh.aabb();
    let size = bounds.size();
    let ratio = |v: f64, d: f64| if d > 0. { (v / d) as f32 } else { 0.5 };
    for &fi in faces {
        let face = mesh.faces.get(fi).ok_or("invalid projected face")?;
        if matches!(view, "auto" | "uv") && face.uvs.len() == face.verts.len() {
            continue;
        }
        if view == "uv" {
            return Err("texture projection 'uv' needs existing UVs. Use unwrap() first".into());
        }
        let axis = if matches!(view, "auto" | "box") {
            let n = mesh.face_normal(fi);
            if n.z.abs() >= n.x.abs().max(n.y.abs()) {
                if n.z >= 0. {
                    "top"
                } else {
                    "bottom"
                }
            } else if n.y.abs() >= n.x.abs() {
                if n.y < 0. {
                    "front"
                } else {
                    "back"
                }
            } else if n.x >= 0. {
                "right"
            } else {
                "left"
            }
        } else {
            view
        };
        mesh.faces[fi].uvs = face
            .verts
            .iter()
            .map(|&vi| {
                let p = mesh.verts[vi] - bounds.min;
                let (x, y, z) = (ratio(p.x, size.x), ratio(p.y, size.y), ratio(p.z, size.z));
                match axis {
                    "front" => [x, z],
                    "back" => [1. - x, z],
                    "left" => [1. - y, z],
                    "right" => [y, z],
                    "bottom" => [x, 1. - y],
                    _ => [x, y],
                }
            })
            .collect();
    }
    Ok(())
}

impl TextureMap {
    /// Apply Sculta's display-space tint as a linear multiplier.
    pub fn tint(&mut self, rgb: [f32; 3], strength: f32) {
        self.scale[..3].copy_from_slice(&rgb.map(|c| crate::export::srgb_to_linear(c) * strength));
    }
}
