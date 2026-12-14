use super::{Channel, Result, TextureMap};
use crate::mesh::Texture;
use crate::{
    export::linear_to_srgb,
    import::{MAX_IMPORT_BYTES, MAX_IMPORT_FACES},
    math::Vec3,
    primitives, Material, PolyMesh,
};
use openusd::ar::Resolver as _;
use openusd::usd::SchemaBase;
use openusd::{ar, gf, usd, usdz};
use openusd_schemas::{
    geom::{self, ImageableExt, Interpolation},
    shade,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    rc::Rc,
};

type Parts = Vec<(String, String, PolyMesh)>;

/// Decode an attached layer or package without consulting the filesystem.
/// Returns unique names, ancestor groups and world-space meshes in metres.
pub fn read_usd_parts(bytes: &[u8], yup: Option<bool>) -> std::result::Result<Parts, String> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("USD exceeds max import size".into());
    }
    let root = if bytes.starts_with(b"PK") {
        "asset.usdz"
    } else {
        "asset.usd"
    };
    let resolver = Resolver {
        root: root.into(),
        allowed: None,
        bytes: Some(bytes.into()),
        cache: Rc::new(ar::DefaultResolver::new()),
        remaining: Rc::new(Cell::new(MAX_IMPORT_BYTES)),
        images: Default::default(),
    };
    decode(resolver, yup).map_err(|e| format!("USD import: {e}"))
}

/// Resolve referenced files only below the root layer's directory.
pub fn read_usd_parts_file(path: &Path, yup: Option<bool>) -> std::result::Result<Parts, String> {
    let root = path
        .canonicalize()
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    let allowed = root.parent().ok_or("missing USD parent")?.to_owned();
    read_file(root, allowed, yup)
}

/// Open a nested asset that shares dependencies with other assets in a catalog.
/// Both the root layer and all its dependencies must resolve inside `directory`.
pub fn read_usd_parts_in(
    path: &Path,
    directory: &Path,
    yup: Option<bool>,
) -> std::result::Result<Parts, String> {
    let allowed = directory.canonicalize().map_err(|e| e.to_string())?;
    let root = path.canonicalize().map_err(|e| e.to_string())?;
    if !allowed.is_dir() || !root.starts_with(&allowed) {
        return Err("USD file outside catalog".into());
    }
    read_file(root, allowed, yup)
}

fn read_file(
    root: PathBuf,
    allowed: PathBuf,
    yup: Option<bool>,
) -> std::result::Result<Parts, String> {
    let path = root.display().to_string();
    let resolver = Resolver {
        root,
        allowed: Some(allowed),
        bytes: None,
        cache: Rc::new(ar::DefaultResolver::new()),
        remaining: Rc::new(Cell::new(MAX_IMPORT_BYTES)),
        images: Default::default(),
    };
    decode(resolver, yup).map_err(|e| format!("USD import {path}: {e}"))
}

// The default resolver searches the host filesystem, even for an anonymous stage.
#[derive(Clone)]
struct Resolver {
    root: PathBuf,
    allowed: Option<PathBuf>,
    bytes: Option<Rc<[u8]>>,
    images: Rc<RefCell<HashMap<String, Texture>>>,
    // Only its unique cache ID is used, never its search or file access methods.
    cache: Rc<ar::DefaultResolver>,
    remaining: Rc<Cell<usize>>,
}

impl ar::Resolver for Resolver {
    fn create_identifier(&self, path: &str, anchor: Option<&ar::ResolvedPath>) -> String {
        if let Some(dir) = anchor.and_then(|a| a.parent()) {
            return dir.join(path).to_string_lossy().into_owned();
        }
        path.to_owned()
    }
    fn resolve(&self, path: &str) -> Option<ar::ResolvedPath> {
        if let Some((package, inner)) = ar::split_package_relative_path_outer(path) {
            let outer = self.resolve(&package)?;
            let outer = outer.to_str()?;
            return usdz::package_contains(self, outer, &inner)
                .then(|| ar::ResolvedPath::new(ar::join_package_relative_path(outer, &inner)));
        }
        if self.bytes.is_some() {
            return (Path::new(path) == self.root).then(|| ar::ResolvedPath::new(&self.root));
        }
        let dir = self.root.parent()?;
        let file = dir.join(path).canonicalize().ok()?;
        (file.starts_with(self.allowed.as_ref()?) && file.is_file())
            .then(|| ar::ResolvedPath::new(file))
    }
    fn resolve_for_new_asset(&self, _: &str) -> Option<ar::ResolvedPath> {
        None
    }
    fn open_asset(&self, path: &ar::ResolvedPath) -> io::Result<Box<dyn ar::Asset>> {
        if let Some((package, inner)) = path
            .to_str()
            .and_then(ar::split_package_relative_path_outer)
        {
            let bytes = usdz::package_entry(self, &package, &inner)?;
            return Ok(Box::new(Cursor::new(bytes)));
        }
        let bytes = if let Some(bytes) = &self.bytes {
            if path.as_ref() != self.root {
                return Err(io::ErrorKind::NotFound.into());
            }
            bytes.to_vec()
        } else {
            let file = path.canonicalize()?;
            if !file.starts_with(
                self.allowed
                    .as_ref()
                    .ok_or(io::ErrorKind::PermissionDenied)?,
            ) || !file.is_file()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let mut bytes = Vec::new();
            std::fs::File::open(file)?
                .take(self.remaining.get() as u64 + 1)
                .read_to_end(&mut bytes)?;
            bytes
        };
        self.remaining.set(
            self.remaining
                .get()
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::other("USD exceeds max import size"))?,
        );
        Ok(Box::new(Cursor::new(bytes)))
    }
    fn cache_id(&self) -> Option<u64> {
        self.cache.cache_id()
    }
    fn modification_timestamp(
        &self,
        _: &str,
        _: &ar::ResolvedPath,
    ) -> Option<std::time::SystemTime> {
        None
    }
}

fn decode(resolver: Resolver, yup: Option<bool>) -> Result<Parts> {
    let _scope = ar::CacheScope::begin();
    let root = resolver
        .root
        .to_str()
        .ok_or("USD path must be UTF-8")?
        .to_owned();
    let stage = usd::Stage::builder()
        .schema_registry(openusd_schemas::schema_registry())
        .resolver(resolver.clone())
        .open(&root)?;
    let scale = geom::stage_meters_per_unit(&stage)?;
    if !scale.is_finite() || scale <= 0. {
        return Err("invalid metersPerUnit".into());
    }
    let yup = yup.unwrap_or(geom::stage_up_axis(&stage)? == geom::UpAxis::Y);
    let mut transforms = geom::XformCache::new(None);
    let mut names = HashSet::new();
    let mut parts = Vec::new();
    let mut remaining = MAX_IMPORT_FACES;
    let mut vertices = MAX_IMPORT_FACES * 3;
    let mut corners_left = MAX_IMPORT_FACES * 6;
    let mut path_budget = MAX_IMPORT_BYTES;
    let predicate = usd::PrimPredicate::DEFAULT.with_instance_proxies(true);
    let mut stack = vec![stage.prim("/")?];
    let mut visits = 0;
    while let Some(prim) = stack.pop() {
        let path = prim.path();
        visits += 1;
        if visits > 16_384 || path.as_str().matches('/').count() > 64 {
            return Err("USD exceeds traversal budget".into());
        }
        path_budget = path_budget
            .checked_sub(path.as_str().len())
            .ok_or("USD exceeds path budget")?;
        stack.extend(prim.filtered_children(predicate)?.into_iter().rev());
        if path.is_abs_root() {
            continue;
        }
        let Some(ty) = prim.type_name()? else {
            continue;
        };
        if !matches!(
            ty.as_str(),
            "Mesh" | "Cube" | "Sphere" | "Cylinder" | "Cone"
        ) {
            continue;
        }
        let imageable = geom::Imageable::from_prim_unchecked(prim.clone());
        if imageable.compute_visibility(None)? == geom::Visibility::Invisible {
            continue;
        }
        let mut mesh = geometry(&prim, ty.as_str(), remaining, vertices)
            .map_err(|e| format!("{path}: {e}"))?;
        if mesh.faces.is_empty() {
            continue;
        }
        remaining = remaining
            .checked_sub(mesh.faces.len())
            .ok_or("USD exceeds max face budget")?;
        vertices = vertices
            .checked_sub(mesh.verts.len())
            .ok_or("USD exceeds max vertex budget")?;
        corners_left = corners_left
            .checked_sub(mesh.faces.iter().map(|f| f.verts.len()).sum())
            .ok_or("USD exceeds face corner budget")?;
        appearance(&prim, &mut mesh, &resolver)?;
        if ty.as_str() == "Mesh" {
            let holes = prim
                .attribute("holeIndices")
                .get::<Vec<i32>>()?
                .unwrap_or_default();
            if !holes.is_empty() {
                let mut skip = vec![false; mesh.faces.len()];
                for index in holes {
                    *skip.get_mut(index as usize).ok_or("invalid hole index")? = true;
                }
                let mut skip = skip.into_iter();
                mesh.faces.retain(|_| !skip.next().unwrap_or_default());
                mesh.compact_unused_verts();
                if mesh.faces.is_empty() {
                    continue;
                }
            }
        }
        let world = transforms.local_to_world_transform(&prim)?;
        mesh.clear_surfaces();
        for p in &mut mesh.verts {
            let q = world.transform(gf::vec3d(p.x, p.y, p.z));
            *p = if yup {
                Vec3::new(q.x, -q.z, q.y)
            } else {
                Vec3::new(q.x, q.y, q.z)
            } * scale;
            if !p.is_finite() {
                return Err(format!("invalid transformed point at {path}").into());
            }
        }
        let left = prim
            .attribute("orientation")
            .get::<openusd::tf::Token>()?
            .is_some_and(|t| t.as_str() == "leftHanded");
        if left != (world.determinant3() < 0.) {
            mesh.flip_winding();
        }
        let base = path.name().ok_or("missing prim name")?;
        let mut name = base.to_owned();
        let mut n = 2;
        while !names.insert(name.clone()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        let group = path
            .parent()
            .map(|p| p.as_str().trim_start_matches('/').to_owned())
            .unwrap_or_default();
        let group = if group == "World" {
            ""
        } else {
            group.strip_prefix("World/").unwrap_or(&group)
        };
        parts.push((name, group.to_owned(), mesh));
    }
    if let Some(error) = stage.composition_errors().first() {
        return Err(format!("composition failed: {error}").into());
    }
    if parts.is_empty() {
        return Err("no visible supported USD geometry".into());
    }
    Ok(parts)
}

fn geometry(prim: &usd::Prim, ty: &str, remaining: usize, vertices: usize) -> Result<PolyMesh> {
    let dimension = |name: &str| -> Result<f64> {
        let v = prim
            .attribute(name)
            .get::<f64>()?
            .ok_or("missing dimension")?;
        if !v.is_finite() || v <= 0. {
            return Err(format!("invalid {name}").into());
        }
        Ok(v)
    };
    match ty {
        "Cube" => {
            let s = dimension("size")?;
            return Ok(primitives::make_box(s, s, s, 0));
        }
        "Sphere" => return Ok(primitives::make_sphere(dimension("radius")?, 32, 16, 0)),
        "Cylinder" | "Cone" => {
            let r = dimension("radius")?;
            let h = dimension("height")?;
            let mut m = if ty == "Cone" {
                primitives::make_cone(r, 0., h, 32, 0)
            } else {
                primitives::make_cylinder(r, h, 32, 0)
            };
            match prim
                .attribute("axis")
                .get::<openusd::tf::Token>()?
                .as_deref()
            {
                Some("X") => m.rotate_deg(0., 90., 0.),
                Some("Y") => m.rotate_deg(-90., 0., 0.),
                Some("Z") | None => {}
                _ => return Err("invalid axis".into()),
            }
            return Ok(m);
        }
        _ => {}
    }
    let points = prim
        .attribute("points")
        .get::<Vec<[f32; 3]>>()?
        .ok_or("missing points")?;
    let counts = prim
        .attribute("faceVertexCounts")
        .get::<Vec<i32>>()?
        .ok_or("missing faceVertexCounts")?;
    let indices = prim
        .attribute("faceVertexIndices")
        .get::<Vec<i32>>()?
        .ok_or("missing faceVertexIndices")?;
    if points.len() > vertices || counts.len() > remaining || indices.len() > MAX_IMPORT_FACES * 6 {
        return Err("USD exceeds geometry budget".into());
    }
    let mut mesh = PolyMesh::new();
    for [x, y, z] in points {
        mesh.add_vert(Vec3::new(x.into(), y.into(), z.into()));
    }
    let mut rest = indices.as_slice();
    for n in counts {
        if n < 3 || n as usize > rest.len() {
            return Err("invalid faceVertexCounts".into());
        }
        let (face, tail) = rest.split_at(n as usize);
        rest = tail;
        if face.iter().any(|&v| v as usize >= mesh.verts.len()) {
            return Err("out-of-range faceVertexIndices".into());
        }
        mesh.add_face(
            face.iter()
                .map(|&v| v as usize)
                .collect::<smallvec::SmallVec<[_; 4]>>(),
            0,
            Some("imported"),
        );
    }
    if !rest.is_empty() {
        return Err("excess faceVertexIndices".into());
    }
    Ok(mesh)
}

fn corners<T: Copy>(prim: &usd::Prim, name: &str, mesh: &PolyMesh) -> Result<Vec<T>>
where
    Vec<T>: openusd::vt::FromValue,
    <Vec<T> as TryFrom<openusd::vt::Value>>::Error: Into<openusd::Error>,
{
    let pv = geom::Primvar::from_attribute(prim.attribute(name)).ok_or("invalid primvar")?;
    let Some(values) = pv.flattened::<Vec<T>>(None)? else {
        return Ok(Vec::new());
    };
    let interp = pv.interpolation()?;
    let mut out = Vec::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        for &v in &f.verts {
            let idx = match interp {
                Interpolation::Constant => 0,
                Interpolation::Uniform => fi,
                Interpolation::Vertex | Interpolation::Varying => v,
                Interpolation::FaceVarying => out.len(),
            };
            out.push(
                *values
                    .get(idx)
                    .ok_or_else(|| format!("invalid {name} interpolation"))?,
            );
        }
    }
    Ok(out)
}

fn appearance(prim: &usd::Prim, mesh: &mut PolyMesh, resolver: &Resolver) -> Result<()> {
    let uv = corners::<[f32; 2]>(prim, "primvars:st", mesh)?;
    let rgb = corners::<[f32; 3]>(prim, "primvars:displayColor", mesh)?;
    let alpha = corners::<f32>(prim, "primvars:displayOpacity", mesh)?;
    let mut index = 0;
    for f in &mut mesh.faces {
        for _ in &f.verts {
            if let Some(&st) = uv.get(index) {
                f.uvs.push(st);
            }
            if !rgb.is_empty() || !alpha.is_empty() {
                let [r, g, b] = rgb
                    .get(index)
                    .copied()
                    .unwrap_or([1.; 3])
                    .map(linear_to_srgb);
                f.colors
                    .push([r, g, b, alpha.get(index).copied().unwrap_or(1.)]);
            }
            index += 1;
        }
    }
    let double = prim
        .attribute("doubleSided")
        .get::<bool>()?
        .unwrap_or_default();
    let base = material(prim, double, resolver)?;
    let mut assigned = vec![false; mesh.faces.len()];
    for child in prim.children()? {
        if child.type_name()?.as_deref() != Some("GeomSubset")
            || child
                .attribute("familyName")
                .get::<openusd::tf::Token>()?
                .as_deref()
                != Some("materialBind")
        {
            continue;
        }
        if let Some(mat) = material(&child, double, resolver)? {
            let id = u16::try_from(mesh.materials.len())?;
            mesh.materials.push(mat);
            for fi in child
                .attribute("indices")
                .get::<Vec<i32>>()?
                .unwrap_or_default()
            {
                mesh.faces
                    .get_mut(fi as usize)
                    .ok_or("invalid material subset face")?
                    .mat_id = id;
                if std::mem::replace(&mut assigned[fi as usize], true) {
                    return Err("overlapping material subsets".into());
                }
            }
        }
    }
    if assigned.contains(&false) && (base.is_some() || !mesh.materials.is_empty() || double) {
        let id = u16::try_from(mesh.materials.len())?;
        mesh.materials.push(base.unwrap_or(Material {
            double_sided: double,
            ..Default::default()
        }));
        for (face, assigned) in mesh.faces.iter_mut().zip(assigned) {
            if !assigned {
                face.mat_id = id;
            }
        }
    }
    Ok(())
}

fn material(prim: &usd::Prim, double_sided: bool, resolver: &Resolver) -> Result<Option<Material>> {
    let api = shade::MaterialBindingAPI::from_prim_unchecked(prim.clone());
    let Some(bound) = api.bound_material("", true)? else {
        return Ok(None);
    };
    let Some(ps) = shade::read_preview_surface(prim.stage(), bound.path())? else {
        return Ok(None);
    };
    let mut m = Material {
        name: bound
            .prim()
            .metadata::<String>("displayName")?
            .unwrap_or_else(|| bound.path().name().unwrap_or("material").to_owned()),
        double_sided,
        ..Default::default()
    };
    if let Some(&color) = ps.diffuse_color.value() {
        m.color[..3].copy_from_slice(&<[f32; 3]>::from(color).map(linear_to_srgb));
    }
    if let Some(&em) = ps.emissive_color.value() {
        let rgb = <[f32; 3]>::from(em);
        m.emissive_strength = rgb.into_iter().fold(1., f32::max);
        m.emissive = rgb.map(|c| linear_to_srgb(c / m.emissive_strength));
    }
    m.color[3] = ps.opacity.value().copied().unwrap_or(1.);
    m.metallic = ps.metallic.value().copied().unwrap_or(0.);
    m.roughness = ps.roughness.value().copied().unwrap_or(0.5);
    m.ior = ps.ior.value().copied().unwrap_or(1.5);
    let shader = prim.stage().prim(ps.shader)?;
    for channel in Channel::ALL {
        let input = shader.attribute(format!("inputs:{}", channel.input().0));
        let links = input.connections()?;
        let Some(link) = links.first() else { continue };
        let tex = shader.stage().prim(link.prim_path())?;
        let map = read_map(resolver, &tex, link, channel)?;
        let [r, g, b, _] = map.scale;
        match channel {
            Channel::Diffuse => m.color[..3].copy_from_slice(&[r, g, b].map(linear_to_srgb)),
            Channel::Emissive => {
                m.emissive_strength = r.max(g).max(b).max(1.);
                m.emissive = [r, g, b].map(|c| linear_to_srgb(c / m.emissive_strength));
            }
            _ => {}
        }
        map.apply(&mut m, channel)?;
    }
    Ok(Some(m))
}

impl Resolver {
    fn texture(&self, file: openusd::sdf::AssetPath) -> Result<Texture> {
        let path = file
            .resolved_path()
            .ok_or_else(|| format!("unresolved USD texture '{}'", file.asset_path()))?;
        if let Some(texture) = self.images.borrow().get(path) {
            return Ok(texture.clone());
        }
        let mut asset = self.open_asset(&ar::ResolvedPath::new(path))?;
        let image = super::texture::image(file.asset_path(), asset.read_all()?.into())?;
        self.images
            .borrow_mut()
            .insert(path.to_owned(), image.clone());
        Ok(image)
    }
}

fn read_map(
    resolver: &Resolver,
    tex: &usd::Prim,
    link: &openusd::sdf::Path,
    channel: Channel,
) -> Result<TextureMap> {
    let value = |key: &str, default: &str| -> Result<String> {
        Ok(tex
            .attribute(key)
            .get::<openusd::tf::Token>()?
            .map(|t| t.to_string())
            .unwrap_or_else(|| default.into()))
    };
    if value("info:id", "")? != "UsdUVTexture" {
        return Err(format!("unsupported Preview Surface connection {link}").into());
    }
    if let Some(st) = tex.attribute("inputs:st").connections()?.first() {
        let reader = tex.stage().prim(st.prim_path())?;
        let primary = match reader
            .attribute("inputs:varname")
            .get::<openusd::vt::Value>()?
        {
            Some(openusd::vt::Value::Token(t)) => t.as_str() == "st",
            Some(openusd::vt::Value::String(s)) => s == "st",
            _ => false,
        };
        if reader
            .attribute("info:id")
            .get::<openusd::tf::Token>()?
            .as_deref()
            != Some("UsdPrimvarReader_float2")
            || !primary
        {
            return Err(format!("unsupported USD texture coordinates {st} (expected st)").into());
        }
    }
    let file = tex
        .attribute("inputs:file")
        .get::<openusd::sdf::AssetPath>()?
        .ok_or("UsdUVTexture missing inputs:file")?;
    let mut map = TextureMap::new(resolver.texture(file)?, channel);
    map.output = link
        .property_suffix()
        .strip_prefix(".outputs:")
        .ok_or("invalid texture output")?
        .into();
    map.scale = tex
        .attribute("inputs:scale")
        .get::<[f32; 4]>()?
        .unwrap_or([1.; 4]);
    map.bias = tex
        .attribute("inputs:bias")
        .get::<[f32; 4]>()?
        .unwrap_or([0.; 4]);
    map.color_space = value("inputs:sourceColorSpace", "auto")?;
    map.wrap_s = value("inputs:wrapS", "useMetadata")?;
    map.wrap_t = value("inputs:wrapT", "useMetadata")?;
    map.filter = value("scenelab:filter", "linear")?;
    Ok(map)
}
