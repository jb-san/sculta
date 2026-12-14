use crate::{
    files::hash,
    text::{header, id, indent, quote, transform, vector},
    Anchor, Artifact, ExportProfile, Material, Model, Origin, PolyMesh, Surface, Trs, Vec3,
};
use anyhow::{anyhow, ensure, Context, Result};
use sculta_core::{render, usd};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
    sync::Arc,
};

pub type Selections = BTreeMap<String, String>;

/// Values in published axes and metres. Models describe geometry choices,
/// while finish and lod are orthogonal selections.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub category: String,
    pub kind: String,
    pub metadata: BTreeMap<String, String>,
    pub profile: ExportProfile,
    pub defaults: Selections,
    pub variants: BTreeMap<String, Vec<String>>,
    pub models: Vec<ModelInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelInfo {
    pub materials: BTreeMap<String, String>,
    pub choices: Selections,
    pub layer: String,
    pub source: Option<String>,
    pub bounds: [[f64; 3]; 2],
    pub parts: BTreeMap<String, String>,
    pub anchors: BTreeMap<String, Surface>,
}
impl Manifest {
    pub fn model(&self, choices: &Selections) -> Result<&ModelInfo> {
        let mut selected = self.defaults.clone();
        for (k, v) in choices {
            ensure!(
                self.variants
                    .get(k)
                    .is_some_and(|values| values.contains(v)),
                "unknown {} variant {k}={v}",
                self.name
            );
            selected.insert(k.clone(), v.clone());
        }
        self.models
            .iter()
            .find(|m| m.choices.iter().all(|(k, v)| selected.get(k) == Some(v)))
            .context("no such model configuration")
    }
}

pub struct Asset {
    pub(crate) name: String,
    category: String,
    kind: String,
    metadata: BTreeMap<String, String>,
    origin: Origin,
    models: Vec<(Selections, Model)>,
    duplicate_axis: bool,
    finishes: BTreeMap<String, Vec<(String, Material)>>,
    collision: bool,
    preview: Option<usize>,
}
impl Asset {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            category: "fixture".into(),
            kind: name.into(),
            metadata: BTreeMap::new(),
            origin: Origin::BottomCenter,
            models: Vec::new(),
            duplicate_axis: false,
            finishes: BTreeMap::new(),
            collision: true,
            preview: Some(512),
        }
    }
    pub fn category(mut self, value: &str) -> Self {
        self.category = value.into();
        self
    }
    pub fn kind(mut self, value: &str) -> Self {
        self.kind = value.into();
        self
    }
    pub fn metadata(mut self, key: &str, value: &str) -> Self {
        self.metadata.insert(key.into(), value.into());
        self
    }
    pub fn origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }
    pub fn collision(mut self, enabled: bool) -> Self {
        self.collision = enabled;
        self
    }
    pub fn preview(mut self, size: Option<usize>) -> Self {
        self.preview = size;
        self
    }
    pub fn model(mut self, model: Model) -> Self {
        self.models.push((Selections::new(), model));
        self
    }
    /// Add one complete combination of geometry selections. The first is default.
    pub fn variant<const N: usize>(mut self, values: [(&str, &str); N], model: Model) -> Self {
        let selections: Selections = values
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        self.duplicate_axis |= selections.len() != N;
        self.models.push((selections, model));
        self
    }
    /// Substitute the named material in every model sharing it, without duplicating geometry.
    pub fn finish(mut self, choice: &str, slot: &str, material: Material) -> Self {
        self.finishes
            .entry(choice.into())
            .or_default()
            .push((slot.into(), material));
        self
    }
    pub fn export(&self, dir: impl AsRef<Path>, profile: ExportProfile) -> Result<Manifest> {
        let (files, manifest) = self.build(profile)?;
        files.write_to(dir)?;
        Ok(manifest)
    }
    pub fn build(&self, profile: ExportProfile) -> Result<(Artifact, Manifest)> {
        let mut files = Artifact::new("asset.usda");
        let manifest = self.publish(profile, &mut files, "")?;
        Ok((files, manifest))
    }
    pub(crate) fn publish(
        &self,
        profile: ExportProfile,
        files: &mut Artifact,
        prefix: &str,
    ) -> Result<Manifest> {
        id(&self.name)?;
        ensure!(!self.duplicate_axis, "duplicate variant axis");
        let (first, default_model) = self
            .models
            .first()
            .context("asset needs at least one model")?;
        let mut defaults = first.clone();
        defaults.insert("lod".into(), "full".into());
        let mut variants = BTreeMap::new();
        let mut combinations = BTreeSet::new();
        for (choices, _) in &self.models {
            ensure!(
                choices.keys().eq(first.keys()) && combinations.insert(choices),
                "inconsistent or duplicate variant axes"
            );
            for (key, value) in choices {
                id(key)?;
                id(value)?;
                ensure!(
                    !matches!(key.as_str(), "lod" | "finish"),
                    "reserved variant set {key}"
                );
                variants
                    .entry(key.clone())
                    .or_insert_with(BTreeSet::new)
                    .insert(value.clone());
            }
        }
        let count = variants
            .values()
            .try_fold(1usize, |n, v| n.checked_mul(v.len()));
        ensure!(
            count == Some(self.models.len()),
            "provide a complete grid of variant choices"
        );
        variants.insert(
            "lod".into(),
            BTreeSet::from(["full".into(), "proxy".into()]),
        );
        let mut ctx = Writer {
            profile,
            prefix,
            files,
            cache: Vec::new(),
            textured_slots: self
                .finishes
                .values()
                .flatten()
                .filter(|(_, mat)| textured(mat))
                .map(|(slot, _)| slot.as_str())
                .collect(),
        };
        let mut models = Vec::new();
        for (i, (choices, model)) in self.models.iter().enumerate() {
            models.push(ctx.model(model, choices, self.origin, self.collision, i)?);
        }
        let base_materials = ctx.cache.len();
        let mut sets = variant_tree(
            &models.iter().collect::<Vec<_>>(),
            &first.keys().collect::<Vec<_>>(),
        )?;
        sets.push_str("variantSet \"lod\" = {\n    \"full\" {}\n    \"proxy\" {\n        over \"Geometry\" (active = false) {}\n        over \"Proxy\" (active = true) {}\n    }\n}\n");
        if !self.finishes.is_empty() {
            let mut values = BTreeSet::from(["original".to_owned()]);
            defaults.insert("finish".into(), "original".into());
            sets.push_str("variantSet \"finish\" = {\n    \"original\" {}\n");
            for (name, edits) in &self.finishes {
                id(name)?;
                ensure!(values.insert(name.clone()), "reserved finish {name}");
                writeln!(sets, "    \"{name}\" {{\n        over \"Looks\" {{")?;
                let mut seen = BTreeSet::new();
                for (slot, mat) in edits {
                    ensure!(seen.insert(slot), "duplicate finish slot {slot}");
                    let slots: Vec<_> = ctx.cache[..base_materials]
                        .iter()
                        .filter(|(m, _)| m.name == *slot)
                        .map(|(_, v)| v.0.clone())
                        .collect();
                    ensure!(!slots.is_empty(), "unknown material {slot}");
                    let (_, path) = ctx.material(mat)?;
                    for label in slots {
                        writeln!(
                            sets,
                            "            over \"{label}\" (references = @{path}@) {{}}"
                        )?;
                    }
                }
                sets.push_str("        }\n    }\n");
            }
            sets.push_str("}\n");
            variants.insert("finish".into(), values);
        }
        // Finish and LOD overrides must be stronger than the referenced
        // geometry. Each nested set is introduced inside its parent choice.
        let mut names = vec!["lod"];
        if !self.finishes.is_empty() {
            names.push("finish");
        }
        if let Some(axis) = first.keys().next() {
            names.push(axis.as_str());
        }
        let root_ref = if first.is_empty() {
            "    prepend references = @./model.usda@\n"
        } else {
            ""
        };
        let variant_layer = format!(
            "{}over \"Asset\" (\n{root_ref}    prepend variantSets = {names:?}\n)\n{{\n{}}}\n",
            header("Asset", profile),
            indent(&sets)
        );
        ctx.files
            .text(&format!("{prefix}variants.usda"), variant_layer)?;
        let mut meta = format!(
            "        string type = {}\n        string fixtureKind = {}\n",
            quote(&self.category)?,
            quote(&self.kind)?
        );
        for (k, v) in &self.metadata {
            id(k)?;
            ensure!(
                !matches!(k.as_str(), "type" | "fixtureKind"),
                "reserved metadata key {k}"
            );
            writeln!(meta, "        string {k} = {}", quote(v)?)?;
        }
        let name = &self.name;
        let mut root =
            header("Asset", profile).replace("\n)\n", "\n    subLayers = [@./variants.usda@]\n)\n");
        writeln!(root,"def Xform \"Asset\" (\n    kind = \"component\"\n    assetInfo = {{\n        string name = \"{name}\"\n    }}\n    customData = {{\n{meta}    }}\n    variants = {{")?;
        for (key, value) in &defaults {
            writeln!(root, "        string {key} = \"{value}\"")?;
        }
        root.push_str("    }\n)\n{\n}\n");
        ctx.files.text(&format!("{prefix}asset.usda"), root)?;
        if let Some(size) = self.preview {
            ensure!((32..=2048).contains(&size), "preview size must be 32..2048");
            let mut merged = PolyMesh::new();
            for p in &default_model.parts {
                merged.append_mesh(&p.trs.transform_mesh(&p.mesh));
            }
            ctx.files.put(
                &format!("{prefix}preview.png"),
                render::render_view_png_bytes(&merged, size, "iso").map_err(|e| anyhow!(e))?,
            )?;
        }
        let manifest = Manifest {
            name: self.name.clone(),
            category: self.category.clone(),
            kind: self.kind.clone(),
            metadata: self.metadata.clone(),
            profile,
            defaults,
            models,
            variants: variants
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect(),
        };
        ctx.files
            .json(&format!("{prefix}manifest.json"), &manifest)?;
        Ok(manifest)
    }
}

fn variant_tree(models: &[&ModelInfo], keys: &[&String]) -> Result<String> {
    let Some((axis, tail)) = keys.split_first() else {
        return Ok(String::new());
    };
    let mut groups = BTreeMap::new();
    for &m in models {
        groups
            .entry(&m.choices[*axis])
            .or_insert_with(Vec::new)
            .push(m);
    }
    let mut out = format!("variantSet \"{axis}\" = {{\n");
    for (value, children) in groups {
        if tail.is_empty() {
            writeln!(
                out,
                "    \"{value}\" (prepend references = @./{}@) {{}}",
                children[0].layer
            )?;
        } else {
            writeln!(
                out,
                "    \"{value}\" (prepend variantSets = \"{}\") {{\n{}    }}",
                tail[0],
                indent(&indent(&variant_tree(&children, tail)?))
            )?;
        }
    }
    out.push_str("}\n");
    Ok(out)
}

fn textured(mat: &Material) -> bool {
    mat.base_color_tex.is_some() || mat.emissive_tex.is_some() || !mat.usd_maps.is_empty()
}

struct Writer<'a> {
    textured_slots: BTreeSet<&'a str>,
    profile: ExportProfile,
    prefix: &'a str,
    files: &'a mut Artifact,
    cache: Vec<(Material, (String, String))>,
}

impl Writer<'_> {
    fn material(&mut self, mat: &Material) -> Result<(String, String)> {
        if let Some((_, entry)) = self.cache.iter().find(|(m, _)| m == mat) {
            return Ok(entry.clone());
        }
        let layer = usd::material_layer(mat).map_err(|e| anyhow!(e))?;
        let key = hash(layer.layer());
        let label = format!("M_{key}");
        let file = format!("materials/{key}.usda");
        self.files.put(&file, layer.layer())?;
        for (k, v) in layer.files() {
            self.files.put(&format!("materials/{k}"), Arc::clone(v))?;
        }
        let up = if self.prefix.is_empty() { "." } else { "../.." };
        let entry = (label, format!("{up}/{file}"));
        self.cache.push((mat.clone(), entry.clone()));
        Ok(entry)
    }
    fn model(
        &mut self,
        model: &Model,
        choices: &Selections,
        mode: Origin,
        collision: bool,
        index: usize,
    ) -> Result<ModelInfo> {
        let prefix = self.prefix;
        let suffix = if index == 0 {
            String::new()
        } else {
            format!("_{index}")
        };
        let profile = self.profile;
        let unit = model.unit.meters_per_unit();
        let bounds = model.bounds()?;
        let origin = mode.resolve(bounds);
        ensure!(origin.is_finite(), "invalid origin");
        let project = |v: Vec3| profile.convert((v - origin) * unit);
        let mut published = sculta_core::math::Aabb::empty();
        published.include(project(bounds.min));
        published.include(project(bounds.max));
        let source_folder = if index == 0 {
            "source/".to_owned()
        } else {
            format!("source/model{suffix}/")
        };
        let mut info = ModelInfo {
            source: model
                .source
                .as_ref()
                .map(|_| format!("{source_folder}source.sculta")),
            materials: BTreeMap::new(),
            choices: choices.clone(),
            layer: format!("model{suffix}.usda"),
            bounds: [published.min.to_array(), published.max.to_array()],
            parts: BTreeMap::new(),
            anchors: BTreeMap::new(),
        };
        let mut geo = Tree::default();
        let mut proxies = Tree::default();
        let mut collisions = Tree::default();
        let mut looks = BTreeMap::new();
        let mut encoded = BTreeMap::new();
        for p in &model.parts {
            let mesh = &p.mesh;
            let center = mesh.aabb().center();
            let position = p.trs.apply_point(center) - origin;
            let trs = Trs {
                translation: position.to_array(),
                ..p.trs
            }
            .to_gltf_space(profile.y(), unit);
            let key = Arc::as_ptr(mesh);
            let file = if let Some(file) = encoded.get(&key) {
                String::clone(file)
            } else {
                let mut local = mesh.as_ref().clone();
                // Project missing UVs in the source basis. A painted surface may
                // only receive a texture when a finish variant is selected.
                let mapped = local
                    .faces
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| {
                        let mat = local.materials.get(f.mat_id as usize)?;
                        (textured(mat) || self.textured_slots.contains(mat.name.as_str()))
                            .then_some(i)
                    })
                    .collect::<Vec<_>>();
                usd::project_uvs(&mut local, &mapped, "auto").map_err(|e| anyhow!(e))?;
                for v in &mut local.verts {
                    *v = profile.convert((*v - center) * unit);
                }
                let bytes = usd::geometry_layer(&local, profile.y()).map_err(|e| anyhow!(e))?;
                let file = format!("geometry/{}.usdc", hash(&bytes));
                self.files.put(&format!("{prefix}{file}"), bytes)?;
                encoded.insert(key, file.clone());
                file
            };
            info.parts.insert(p.path.clone(), file.clone());
            let mut binding = String::new();
            let mut api = "";
            if !mesh.materials.is_empty() {
                let slots: BTreeSet<_> = mesh.faces.iter().map(|f| f.mat_id).collect();
                for &slot in &slots {
                    let mat = mesh
                        .materials
                        .get(slot as usize)
                        .context("invalid material index")?;
                    let (label, path) = self.material(mat)?;
                    let rel = format!("rel material:binding = </Model/Looks/{label}>");
                    info.materials.insert(label.clone(), mat.name.clone());
                    looks.insert(label, path);
                    if slots.len() == 1 {
                        api = "    prepend apiSchemas = [\"MaterialBindingAPI\"]\n";
                        writeln!(binding, "{rel}")?;
                    } else {
                        writeln!(binding,"over \"Faces_{slot}\" (prepend apiSchemas = [\"MaterialBindingAPI\"]) {{\n    {rel}\n}}")?;
                    }
                }
            }
            let name = p.path.rsplit('/').next().context("missing part name")?;
            geo.add(
                &p.path,
                format!(
                    "def \"{name}\" (\n    prepend references = @./{file}@\n{api})\n{{\n{}{}}}\n",
                    indent(&transform(trs)?),
                    indent(&binding)
                ),
            );
            let size = profile.convert(mesh.aabb().size() * unit).to_array();
            let mut box_trs = trs;
            for (s, d) in box_trs.scale.iter_mut().zip(size) {
                *s *= d.abs().max(0.0001);
            }
            let ops = indent(&transform(box_trs)?);
            let color = mesh.materials.first().map_or([0.5; 4], |m| m.color);
            let rgb = [color[0], color[1], color[2]]
                .map(|v| sculta_core::export::srgb_to_linear(v) as f64);
            proxies.add(&p.path,format!("def Cube \"{name}\" {{\n    double size = 1\n    color3f[] primvars:displayColor = [{}]\n{ops}}}\n",vector(rgb)));
            if collision {
                collisions.add(&p.path,format!("def Cube \"{name}\" (prepend apiSchemas = [\"PhysicsCollisionAPI\"]) {{\n    double size = 1\n    bool physics:collisionEnabled = true\n    uniform token purpose = \"guide\"\n    token visibility = \"invisible\"\n{ops}}}\n"));
            }
        }
        let mut anchors = String::new();
        let floor = Anchor::point(
            "FloorContact",
            [bounds.center().x, bounds.center().y, bounds.min.z],
        )
        .role("floor_contact");
        for a in std::iter::once(&floor).chain(&model.anchors) {
            let surface = a.publish(profile, origin, unit)?;
            let [w, d] = surface.size;
            writeln!(anchors,"def Xform \"{}\" {{\n    custom token sculta:role = \"{}\"\n    custom double2 sculta:size = ({w}, {d})\n{}}}",a.name,a.role,indent(&transform(surface.trs())?))?;
            ensure!(
                info.anchors.insert(a.name.clone(), surface).is_none(),
                "duplicate anchor {}",
                a.name
            );
        }
        let mut sublayers = Vec::new();
        for (file, group, body) in [
            ("anchors", "Anchors", anchors),
            ("collision", "Collision", collisions.render()),
        ] {
            if body.is_empty() {
                continue;
            }
            let layer = format!("{file}{suffix}.usda");
            self.files.text(
                &format!("{prefix}{layer}"),
                format!(
                    "{}over \"Model\" {{\n    def Xform \"{group}\" {{\n{}    }}\n}}\n",
                    header("Model", profile),
                    indent(&indent(&body))
                ),
            )?;
            sublayers.push(format!("@./{layer}@"));
        }
        let mut layer = header("Model", profile).replace(
            "\n)\n",
            &format!("\n    subLayers = [{}]\n)\n", sublayers.join(", ")),
        );
        layer.push_str("def Xform \"Model\" {\n    def Scope \"Looks\" {\n");
        for (name, file) in looks {
            writeln!(
                layer,
                "        def Material \"{name}\" (prepend references = @{file}@) {{}}"
            )?;
        }
        writeln!(layer,"    }}\n    def Xform \"Geometry\" {{\n{}    }}\n    def Xform \"Proxy\" (active = false) {{\n{}    }}\n}}",indent(&indent(&geo.render())),indent(&indent(&proxies.render())))?;
        self.files.text(&format!("{prefix}{}", info.layer), layer)?;
        if let (Some(script), Some(path)) = (&model.source, &info.source) {
            self.files
                .text(&format!("{prefix}{path}"), script.clone())?;
            for (name, input) in &model.inputs {
                self.files
                    .put(&format!("{prefix}{source_folder}{name}"), Arc::clone(input))?;
            }
        }
        Ok(info)
    }
}

#[derive(Default)]
struct Tree {
    children: BTreeMap<String, Tree>,
    leaves: Vec<String>,
}
impl Tree {
    fn add(&mut self, path: &str, body: String) {
        let mut node = self;
        if let Some((parent, _)) = path.rsplit_once('/') {
            for segment in parent.split('/') {
                node = node.children.entry(segment.into()).or_default();
            }
        }
        node.leaves.push(body);
    }
    fn render(&self) -> String {
        let mut text = self.leaves.concat();
        for (name, node) in &self.children {
            text.push_str(&format!(
                "def Xform \"{name}\" {{\n{}}}\n",
                indent(&node.render())
            ));
        }
        text
    }
}
