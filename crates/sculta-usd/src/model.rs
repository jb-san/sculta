use crate::{text, PolyMesh, Scene, Trs, Unit, Vec3};
use anyhow::{anyhow, ensure, Result};
use sculta_core::math::Aabb;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Default, Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportProfile {
    #[default]
    YUpMeters,
    ZUpMeters,
}
impl ExportProfile {
    pub(crate) fn y(self) -> bool {
        self == Self::YUpMeters
    }
    pub(crate) fn axis(self) -> &'static str {
        if self.y() {
            "Y"
        } else {
            "Z"
        }
    }
    pub(crate) fn convert(self, v: Vec3) -> Vec3 {
        if self.y() {
            Vec3::new(v.x, v.z, -v.y)
        } else {
            v
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub enum Origin {
    #[default]
    BottomCenter,
    AsAuthored,
    Point([f64; 3]),
}
impl Origin {
    pub(crate) fn resolve(self, bounds: Aabb) -> Vec3 {
        match self {
            Self::BottomCenter => Vec3::new(bounds.center().x, bounds.center().y, bounds.min.z),
            Self::AsAuthored => Vec3::ZERO,
            Self::Point(p) => Vec3::from_array(p),
        }
    }
}

/// A point or rectangular patch in the model's Z-up coordinates. Width
/// follows local X, depth local Y. The outward normal is local Z.
#[derive(Debug, Clone)]
pub struct Anchor {
    pub name: String,
    pub role: String,
    pub center: [f64; 3],
    pub size: [f64; 2],
    pub rotation_deg: [f64; 3],
}
impl Anchor {
    pub fn point(name: &str, center: [f64; 3]) -> Self {
        Self {
            name: name.into(),
            role: "point".into(),
            center,
            size: [0.; 2],
            rotation_deg: [0.; 3],
        }
    }
    pub fn surface(name: &str, center: [f64; 3], size: [f64; 2]) -> Self {
        Self {
            role: "product_surface".into(),
            size,
            ..Self::point(name, center)
        }
    }
    pub fn role(mut self, role: &str) -> Self {
        self.role = role.into();
        self
    }
    pub fn rotation(mut self, degrees: [f64; 3]) -> Self {
        self.rotation_deg = degrees;
        self
    }
    pub(crate) fn publish(
        &self,
        profile: ExportProfile,
        origin: Vec3,
        meters: f64,
    ) -> Result<Surface> {
        text::id(&self.name)?;
        text::id(&self.role)?;
        let [w, d] = self.size;
        ensure!(
            w.is_finite()
                && d.is_finite()
                && ((w > 0. && d > 0.) || (w == 0. && d == 0. && self.role != "product_surface")),
            "invalid anchor size for {}",
            self.name
        );
        let trs = Trs::from_translation_rot_deg_scale(
            Vec3::from_array(self.center) - origin,
            Vec3::from_array(self.rotation_deg),
            Vec3::splat(1.),
        )
        .to_gltf_space(profile.y(), meters);
        text::transform(trs)?;
        Ok(Surface {
            role: self.role.clone(),
            center: trs.translation,
            rotation: trs.rotation,
            size: [w * meters, d * meters],
            profile,
        })
    }
}
/// Published anchor pose in metres, rotation stored in XYZW order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Surface {
    pub role: String,
    pub center: [f64; 3],
    pub rotation: [f64; 4],
    pub size: [f64; 2],
    pub profile: ExportProfile,
}
impl Surface {
    pub(crate) fn trs(&self) -> Trs {
        Trs {
            translation: self.center,
            rotation: self.rotation,
            scale: [1.; 3],
        }
    }
    /// Return a surface-local point in stage coordinates. Reject off-surface placements.
    pub fn point(&self, offset: [f64; 2], lift: f64) -> Result<[f64; 3]> {
        ensure!(
            lift.is_finite() && offset.iter().zip(self.size).all(|(v, s)| v.abs() <= s / 2.),
            "point outside anchor"
        );
        Ok(self
            .trs()
            .apply_point(self.profile.convert(Vec3::new(offset[0], offset[1], lift)))
            .to_array())
    }
}
#[derive(Clone)]
pub(crate) struct Part {
    pub path: String,
    pub mesh: Arc<PolyMesh>,
    pub trs: Trs,
}
#[derive(Clone, Default)]
pub struct Model {
    pub(crate) unit: Unit,
    pub(crate) parts: Vec<Part>,
    pub(crate) anchors: Vec<Anchor>,
    pub(crate) source: Option<String>,
    pub(crate) inputs: BTreeMap<String, Arc<[u8]>>,
}
impl Model {
    pub fn new(unit: Unit) -> Self {
        Self {
            unit,
            ..Default::default()
        }
    }
    pub fn from_scene(scene: &Scene) -> Result<Self> {
        scene.require_unperturbed_session()?;
        let parts = scene
            .placed_nodes()
            .map(|n| Part {
                path: if let Some(g) = n.group {
                    format!("{g}/{}", n.name)
                } else {
                    n.name.to_owned()
                },
                mesh: Arc::clone(n.mesh),
                trs: n.trs,
            })
            .collect();
        Ok(Self {
            parts,
            ..Self::new(scene.unit)
        })
    }
    /// Evaluate Sculta-Pipe with only the supplied files accessible.
    pub fn script(code: &str, inputs: &BTreeMap<String, Arc<[u8]>>) -> Result<Self> {
        let mut scene = Scene::new();
        scene.strict_manifold = true;
        scene.allow_fs_import = false;
        for (name, data) in inputs {
            text::relative(name)?;
            scene.insert_asset(name, data.to_vec());
        }
        sculta_lang::eval_script(&mut scene, sculta_lang::Dialect::Pipe, code)
            .map_err(|e| anyhow!(e))?;
        let mut model = Self::from_scene(&scene)?;
        model.source = Some(code.to_owned());
        model.inputs = inputs.clone();
        Ok(model)
    }
    pub fn part(self, path: &str, mesh: PolyMesh) -> Self {
        self.place(path, Arc::new(mesh), Trs::IDENTITY)
    }
    pub fn place(mut self, path: &str, mesh: Arc<PolyMesh>, trs: Trs) -> Self {
        self.parts.push(Part {
            path: path.into(),
            mesh,
            trs,
        });
        self
    }
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchors.push(anchor);
        self
    }
    pub fn top_surface(self, name: &str, part: &str) -> Result<Self> {
        let p = self
            .parts
            .iter()
            .find(|p| p.path == part)
            .ok_or_else(|| anyhow!("unknown part {part}"))?;
        let b = p.mesh.aabb();
        ensure!(
            !p.trs.has_rotation(),
            "top_surface requires axis-aligned part, use an explicit anchor for rotated parts"
        );
        let b = p.trs.transform_aabb(b);
        Ok(self.anchor(Anchor::surface(
            name,
            [b.center().x, b.center().y, b.max.z],
            [b.size().x, b.size().y],
        )))
    }
    pub(crate) fn bounds(&self) -> Result<Aabb> {
        ensure!(!self.parts.is_empty(), "empty asset");
        let mut paths = BTreeSet::new();
        let mut b = Aabb::empty();
        for p in &self.parts {
            for segment in p.path.split('/') {
                text::id(segment)?;
            }
            ensure!(paths.insert(p.path.as_str()), "duplicate part {}", p.path);
            text::transform(p.trs)?;
            ensure!(
                !p.mesh.faces.is_empty()
                    && !p.mesh.verts.is_empty()
                    && p.mesh
                        .faces
                        .iter()
                        .all(|f| f.verts.len() >= 3
                            && f.verts.iter().all(|v| *v < p.mesh.verts.len())),
                "invalid geometry at {}",
                p.path
            );
            for &v in &p.mesh.verts {
                let v = p.trs.apply_point(v);
                ensure!(v.is_finite(), "non-finite point at {}", p.path);
                b.include(v);
            }
        }
        for path in &paths {
            for (i, _) in path.match_indices('/') {
                ensure!(!paths.contains(&path[..i]), "mesh used as parent at {path}");
            }
        }
        Ok(b)
    }
}
