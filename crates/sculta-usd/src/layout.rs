use crate::{
    asset::Selections,
    text::{header, id, indent, relative, transform},
    Artifact, Asset, ExportProfile, Manifest, Surface, Trs, Unit, Vec3,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Placement {
    pub name: String,
    pub asset: String,
    pub at: [f64; 3],
    #[serde(default)]
    pub yaw: f64,
    #[serde(default = "instanceable")]
    pub instanceable: bool,
    #[serde(default)]
    pub choices: Selections,
}
fn instanceable() -> bool {
    true
}
impl Placement {
    pub fn new(name: &str, asset: &str, at: [f64; 3]) -> Self {
        Self {
            name: name.into(),
            asset: asset.into(),
            at,
            yaw: 0.,
            instanceable: true,
            choices: Selections::new(),
        }
    }
    pub fn yaw(mut self, degrees: f64) -> Self {
        self.yaw = degrees;
        self
    }
    pub fn editable(mut self) -> Self {
        self.instanceable = false;
        self
    }
    pub fn select(mut self, set: &str, value: &str) -> Self {
        self.choices.insert(set.into(), value.into());
        self
    }
    fn pose(&self, profile: ExportProfile) -> Trs {
        let rotation = if profile.y() {
            [0., self.yaw, 0.]
        } else {
            [0., 0., self.yaw]
        };
        Trs::from_translation_rot_deg_scale(
            Vec3::from_array(self.at),
            Vec3::from_array(rotation),
            Vec3::splat(1.),
        )
    }
    pub fn anchor(&self, manifest: &Manifest, name: &str) -> Result<Surface> {
        ensure!(manifest.name == self.asset, "wrong asset manifest");
        let s = manifest
            .model(&self.choices)?
            .anchors
            .get(name)
            .context("unknown anchor")?;
        let pose = self.pose(manifest.profile);
        transform(pose)?;
        let world = pose.compose(&s.trs()).context("invalid anchor pose")?;
        Ok(Surface {
            center: world.translation,
            rotation: world.rotation,
            ..s.clone()
        })
    }
}

struct Link {
    path: String,
    profile: ExportProfile,
    unit: Unit,
    manifest: Option<Manifest>,
}

/// Lightweight stage referencing existing assets. No mesh import or flattening.
pub struct Layout {
    profile: ExportProfile,
    links: BTreeMap<String, Link>,
    placements: Vec<Placement>,
    names: BTreeSet<String>,
}
impl Layout {
    pub fn new(profile: ExportProfile) -> Self {
        Self {
            profile,
            links: BTreeMap::new(),
            placements: Vec::new(),
            names: BTreeSet::new(),
        }
    }
    /// Rebuild a stage from a catalog index and its manifests, without decoding meshes.
    /// Write the resulting layer alongside the index to preserve relative references.
    pub fn from_catalog(index: impl AsRef<Path>) -> Result<Self> {
        #[derive(Deserialize)]
        struct Index {
            profile: ExportProfile,
            assets: BTreeMap<String, String>,
            placements: Vec<Placement>,
        }
        let index = index.as_ref().canonicalize()?;
        let root = index.parent().context("missing catalog directory")?;
        let data: Index = serde_json::from_slice(&std::fs::read(&index)?)?;
        let mut layout = Self::new(data.profile);
        for (key, path) in data.assets {
            relative(&path)?;
            let entry = root.join(&path);
            let manifest = entry.with_file_name("manifest.json").canonicalize()?;
            ensure!(
                entry.canonicalize()?.starts_with(root) && manifest.starts_with(root),
                "asset outside catalog"
            );
            let m: Manifest = serde_json::from_slice(&std::fs::read(manifest)?)?;
            ensure!(key == m.name, "catalog name mismatch for {key}");
            layout.register(&path, m)?;
        }
        for p in data.placements {
            layout.place(p)?;
        }
        Ok(layout)
    }

    /// Build just the referencing layer. Dependencies remain in place.
    pub fn write_to(&self, directory: impl AsRef<Path>) -> Result<()> {
        let mut layer = Artifact::new("world.usda");
        layer.text("world.usda", self.layer()?)?;
        layer.write_to(directory)
    }

    /// Repackage an edited catalog using only the indexed runtime dependencies.
    /// Geometry is copied byte for byte, without importing or tessellating it.
    pub fn repackage(index: impl AsRef<Path>) -> Result<()> {
        #[derive(Deserialize)]
        struct RuntimeFiles {
            dependencies: Vec<String>,
        }
        let index = index.as_ref().canonicalize()?;
        let root = index.parent().context("missing catalog directory")?;
        let layout = Self::from_catalog(&index)?;
        let data: RuntimeFiles = serde_json::from_slice(&std::fs::read(&index)?)?;
        let mut stage = Artifact::new("world.usda");
        stage.text("world.usda", layout.layer()?)?;
        for path in data.dependencies {
            relative(&path)?;
            ensure!(
                (path.starts_with("materials/") || path.starts_with("assets/"))
                    && !path.contains("/source/")
                    && matches!(
                        path.rsplit('.').next(),
                        Some("usda" | "usdc" | "jpg" | "png")
                    ),
                "invalid runtime dependency {path}"
            );
            let file = root.join(&path).canonicalize()?;
            ensure!(
                file.starts_with(root) && file.is_file(),
                "dependency outside catalog"
            );
            stage.put(&path, std::fs::read(file)?)?;
        }
        for link in layout.links.values() {
            ensure!(
                stage.files.contains_key(&link.path),
                "missing asset {}",
                link.path
            );
        }
        let mut output = Artifact::new("world.usda");
        output.text("world.usda", layout.layer()?)?;
        output.put("world.usdz", stage.usdz()?)?;
        output.write_to(root)
    }

    /// Point to an existing USD default prim. Explicit source conventions keep
    /// placement independent of layer metadata that references do not convert.
    pub fn reference(
        &mut self,
        key: &str,
        path: &str,
        source: ExportProfile,
        unit: Unit,
    ) -> Result<()> {
        relative(path)?;
        id(key)?;
        ensure!(
            sculta_core::usd::is_usd(path.rsplit('.').next().unwrap_or_default()),
            "expected USD file"
        );
        ensure!(!self.links.contains_key(key), "duplicate asset {key}");
        self.links.insert(
            key.into(),
            Link {
                path: path.into(),
                profile: source,
                unit,
                manifest: None,
            },
        );
        Ok(())
    }
    pub fn register(&mut self, path: &str, manifest: Manifest) -> Result<()> {
        ensure!(
            manifest.profile == self.profile,
            "profile mismatch, use reference() for explicit conversion"
        );
        let name = manifest.name.clone();
        self.reference(&name, path, manifest.profile, Unit::Meter)?;
        self.links.get_mut(&name).context("missing link")?.manifest = Some(manifest);
        Ok(())
    }
    pub fn place(&mut self, p: Placement) -> Result<()> {
        id(&p.name)?;
        let link = self
            .links
            .get(&p.asset)
            .context("unknown placement asset")?;
        if let Some(m) = &link.manifest {
            m.model(&p.choices)?;
        }
        for (k, v) in &p.choices {
            id(k)?;
            id(v)?;
        }
        transform(p.pose(self.profile))?;
        ensure!(
            self.names.insert(p.name.clone()),
            "duplicate placement {}",
            p.name
        );
        self.placements.push(p);
        Ok(())
    }
    pub fn placements(&self) -> &[Placement] {
        &self.placements
    }
    pub fn anchor(&self, placement: &str, name: &str) -> Result<Surface> {
        let p = self
            .placements
            .iter()
            .find(|p| p.name == placement)
            .context("unknown placement")?;
        p.anchor(
            self.links[&p.asset]
                .manifest
                .as_ref()
                .context("missing asset manifest")?,
            name,
        )
    }
    pub fn layer(&self) -> Result<String> {
        let mut stage = header("World", self.profile);
        stage.push_str("def Xform \"World\" (kind = \"assembly\") {\n");
        for p in &self.placements {
            let link = &self.links[&p.asset];
            let mut meta = format!(
                "    prepend references = @./{}@\n    instanceable = {}\n",
                link.path, p.instanceable
            );
            if !p.choices.is_empty() {
                meta.push_str("    variants = {\n");
                for (k, v) in &p.choices {
                    writeln!(meta, "        string {k} = \"{v}\"")?;
                }
                meta.push_str("    }\n");
            }
            let mut pose = p.pose(self.profile);
            let name = &p.name;
            let block = if link.manifest.is_some() {
                format!(
                    "def Xform \"{name}\" (\n{meta}) {{\n{}}}\n",
                    indent(&transform(pose)?)
                )
            } else {
                // Never replace a referenced root's authored transform order.
                let angle = match (link.profile.y(), self.profile.y()) {
                    (false, true) => -90.,
                    (true, false) => 90.,
                    _ => 0.,
                };
                let basis = Trs::from_translation_rot_deg_scale(
                    Vec3::ZERO,
                    Vec3::new(angle, 0., 0.),
                    Vec3::splat(1.),
                );
                pose = pose
                    .compose(&basis)
                    .context("unsupported external transform")?;
                pose.scale = [link.unit.meters_per_unit(); 3];
                format!(
                    "def Xform \"{name}\" {{\n{}    def \"Contents\" (\n{}    ) {{}}\n}}\n",
                    indent(&transform(pose)?),
                    indent(&meta)
                )
            };
            stage.push_str(&indent(&block));
        }
        stage.push_str("}\n");
        Ok(stage)
    }
}

/// A self-contained library with shared materials and a layout. Standalone
/// Layout is also usable against an existing on-disk library.
pub struct Catalog {
    files: Artifact,
    layout: Layout,
}
impl Catalog {
    pub fn new(profile: ExportProfile) -> Self {
        Self {
            files: Artifact::new("world.usda"),
            layout: Layout::new(profile),
        }
    }
    pub fn add(&mut self, asset: &Asset) -> Result<()> {
        id(&asset.name)?;
        let prefix = format!("assets/{}/", asset.name);
        let mut next = Artifact::new("world.usda");
        let m = asset.publish(self.layout.profile, &mut next, &prefix)?;
        for (name, bytes) in &next.files {
            if let Some(old) = self.files.files.get(name) {
                ensure!(old == bytes, "conflicting catalog entry {name}");
            }
        }
        self.layout.register(&format!("{prefix}asset.usda"), m)?;
        self.files.files.extend(next.files);
        Ok(())
    }
    pub fn layout(&self) -> &Layout {
        &self.layout
    }
    pub fn place(&mut self, p: Placement) -> Result<()> {
        self.layout.place(p)
    }
    pub fn build(&self) -> Result<Artifact> {
        let mut files = self.files.clone();
        files.text("world.usda", self.layout.layer()?)?;
        let index: BTreeMap<_, _> = self
            .layout
            .links
            .iter()
            .map(|(k, l)| (k, &l.path))
            .collect();
        let index = serde_json::json!({
            "assets": index,
            "profile": self.layout.profile,
            "placements": self.layout.placements,
            "dependencies": files.runtime_files().map(|(name,_)| name).collect::<Vec<_>>(),
        });
        files.json("catalog.json", &index)?;
        Ok(files)
    }
    pub fn export(&self, dir: impl AsRef<Path>) -> Result<()> {
        self.build()?.write_to(dir)
    }
}
