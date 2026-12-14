use super::{Channel, Result, TextureMap, UsdAsset};
use crate::{export::srgb_to_linear, instancing::Trs, mesh::Pivot, Material, PolyMesh, Unit};
use openusd::{
    gf,
    sdf::{
        self, AbstractData,
        Variability::{Uniform, Varying},
    },
    usda, usdc,
    vt::Value,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    io::Cursor,
};

/// Write one mesh to a single file. Use USDZ if the material has textures.
pub fn write_usd_bytes(
    mesh: &PolyMesh,
    name: &str,
    ext: &str,
    unit: Unit,
) -> std::result::Result<Vec<u8>, String> {
    mesh_asset(mesh, name, ext, unit)?.into_bytes()
}

/// Build one mesh with any required texture files.
pub fn mesh_asset(
    mesh: &PolyMesh,
    name: &str,
    ext: &str,
    unit: Unit,
) -> std::result::Result<UsdAsset, String> {
    write_scene([(name, None, mesh, None, Trs::IDENTITY)], ext, unit, false)
}

pub(crate) fn write_scene<'a>(
    nodes: impl IntoIterator<Item = Part<'a>>,
    ext: &str,
    unit: Unit,
    assembly: bool,
) -> std::result::Result<UsdAsset, String> {
    encode(nodes, ext, unit, assembly).map_err(|e| format!("USD export: {e}"))
}

type Part<'a> = (&'a str, Option<&'a str>, &'a PolyMesh, Option<Pivot>, Trs);

fn layer(unit: Unit, default: &str) -> sdf::Data {
    let mut data = sdf::Data::rooted();
    let root = sdf::Path::abs_root();
    data.set_field(&root, "defaultPrim", token(default));
    data.set_field(
        &root,
        "metersPerUnit",
        Value::Double(unit.meters_per_unit()),
    );
    data.set_field(&root, "upAxis", token("Z"));
    data
}

fn serialize(data: &sdf::Data, ext: &str) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    match ext {
        "usda" => usda::TextWriter::write(data, &mut out)?,
        "usd" | "usdc" | "usdz" => usdc::CrateWriter::write(data, &mut out)?,
        _ => return Err(format!("unknown USD format '{ext}'").into()),
    }
    Ok(out.into_inner())
}

fn encode<'a>(
    parts: impl IntoIterator<Item = Part<'a>>,
    ext: &str,
    unit: Unit,
    assembly: bool,
) -> Result<UsdAsset> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let mut asset = UsdAsset::default();
    let mut data = layer(unit, "World");
    define(&mut data, "/World", "Xform")?;
    let mut used = HashSet::new();
    let mut groups = BTreeMap::new();
    let mut prototypes = BTreeMap::new();
    for (name, group, mesh, pivot, mut trs) in parts {
        let mut parent = "/World".to_string();
        for segment in group
            .unwrap_or_default()
            .split('/')
            .filter(|s| !s.is_empty())
        {
            let key = (parent.clone(), segment);
            if let Some(path) = groups.get(&key) {
                parent = String::clone(path);
            } else {
                parent = unique_path(&mut used, &parent, segment);
                define(&mut data, &parent, "Xform")?;
                groups.insert(key, parent.clone());
            }
        }
        let path = unique_path(&mut used, &parent, name);
        if !assembly {
            let placed;
            let mesh = if trs.is_identity() {
                mesh
            } else {
                placed = trs.transform_mesh(mesh);
                &placed
            };
            write_mesh(&mut data, &path, mesh, &mut asset, Some("textures/"))?;
            continue;
        }
        // Keep explicit prototype origins. Named parts are already in world space.
        let mut local = Cow::Borrowed(mesh);
        if let Some(mode) = pivot {
            let p = mode.resolve(mesh);
            trs = Trs::from_translation(p);
            local.to_mut().translate(-p);
        }
        let key = (std::ptr::from_ref(mesh), pivot.is_some());
        let file = if let Some(file) = prototypes.get(&key) {
            String::clone(file)
        } else {
            let mut part = layer(unit, "Part");
            write_mesh(
                &mut part,
                "/Part",
                &local,
                &mut asset,
                Some("parts/textures/"),
            )?;
            let id = path.rsplit('/').next().ok_or("missing component name")?;
            // Numbered siblings with identical local layers can share a file
            // even after load_scene has made them independently editable.
            let stem = id
                .rsplit_once('_')
                .filter(|(base, suffix)| !base.is_empty() && suffix.parse::<usize>().is_ok())
                .map_or(id, |(base, _)| base);
            let file = asset.add_file(
                &format!("parts/{stem}-"),
                "usdc",
                serialize(&part, "usdc")?.into(),
            )?;
            prototypes.insert(key, file.clone());
            file
        };
        reference(&mut data, &path, &file, trs)?;
    }
    if used.is_empty() {
        return Err("cannot export an empty scene".into());
    }
    asset.layer = serialize(&data, &ext)?;
    if ext == "usdz" {
        asset.package()
    } else {
        Ok(asset)
    }
}

fn reference(data: &mut sdf::Data, path: &str, file: &str, trs: Trs) -> Result<()> {
    if !trs
        .translation
        .iter()
        .chain(&trs.rotation)
        .chain(&trs.scale)
        .all(|c| c.is_finite())
    {
        return Err(format!("invalid USD placement at {path}").into());
    }
    define(data, path, "")?;
    let reference = sdf::Reference {
        asset_path: format!("./{file}"),
        ..Default::default()
    };
    data.set_field(
        &sdf::Path::new(path)?,
        "references",
        Value::ReferenceListOp(sdf::ReferenceListOp::prepended([reference])),
    );
    let mut ops = vec!["xformOp:translate".into()];
    attr(
        data,
        path,
        "xformOp:translate",
        "double3",
        Value::Vec3d(trs.translation.into()),
    )?;
    if trs.rotation != Trs::IDENTITY.rotation {
        let [x, y, z, w] = trs.rotation;
        attr(
            data,
            path,
            "xformOp:orient",
            "quatd",
            Value::Quatd(gf::quatd(w, x, y, z)),
        )?;
        ops.push("xformOp:orient".into());
    }
    if trs.scale != Trs::IDENTITY.scale {
        attr(
            data,
            path,
            "xformOp:scale",
            "double3",
            Value::Vec3d(trs.scale.into()),
        )?;
        ops.push("xformOp:scale".into());
    }
    attr(data, path, "xformOpOrder", "token[]", Value::TokenVec(ops))
}

fn unique_path(used: &mut HashSet<String>, parent: &str, name: &str) -> String {
    let mut id = name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_");
    if id.is_empty() || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, '_');
    }
    let base = format!("{parent}/{id}");
    let mut path = base.clone();
    let mut suffix = 2;
    while !used.insert(path.clone()) {
        path = format!("{base}_{suffix}");
        suffix += 1;
    }
    path
}

fn token(s: &str) -> Value {
    Value::Token(s.into())
}

fn define(data: &mut sdf::Data, path: &str, ty: &str) -> Result<()> {
    sdf::PrimSpec::new(data, path, sdf::Specifier::Def, ty)?;
    Ok(())
}

fn attr(data: &mut sdf::Data, path: &str, name: &str, ty: &str, value: Value) -> Result<()> {
    let variability = match name {
        "scenelab:filter" | "xformOpOrder" | "subdivisionScheme" | "doubleSided" | "info:id"
        | "elementType" | "familyName" => Uniform,
        _ => Varying,
    };
    let mut a = sdf::AttributeSpec::new(data, format!("{path}.{name}"), ty, variability, false)?;
    a.set_default(value)?;
    if name.starts_with("primvars:") {
        a.set("interpolation", token("faceVarying"));
    }
    Ok(())
}

fn write_mesh(
    data: &mut sdf::Data,
    path: &str,
    mesh: &PolyMesh,
    asset: &mut UsdAsset,
    directory: Option<&str>,
) -> Result<()> {
    if mesh.faces.is_empty() || mesh.verts.is_empty() {
        return Err(format!("empty mesh at {path}").into());
    }
    let mut projected = Cow::Borrowed(mesh);
    let missing: Vec<_> = mesh
        .faces
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.uvs.len() != f.verts.len()
                && mesh.materials.get(f.mat_id as usize).is_some_and(|m| {
                    !m.usd_maps.is_empty() || m.base_color_tex.is_some() || m.emissive_tex.is_some()
                })
        })
        .map(|(i, _)| i)
        .collect();
    if !missing.is_empty() {
        super::project_uvs(projected.to_mut(), &missing, "auto")?;
    }
    let mesh = projected.as_ref();
    define(data, path, "Mesh")?;
    let mut points = Vec::with_capacity(mesh.verts.len());
    for v in &mesh.verts {
        let p = v.to_array().map(|x| x as f32);
        if !p.iter().all(|x| x.is_finite()) {
            return Err(format!("invalid point at {path}").into());
        }
        points.push(gf::Vec3f::from(p));
    }
    let mut counts = Vec::with_capacity(mesh.faces.len());
    let mut indices = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let mut alpha = Vec::new();
    let has_uv = mesh.faces.iter().any(|f| !f.uvs.is_empty());
    let has_colors = mesh.faces.iter().any(|f| !f.colors.is_empty());
    let mut subsets = BTreeMap::<u16, Vec<i32>>::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.verts.len() < 3 || f.verts.iter().any(|&v| v >= points.len()) {
            return Err(format!("invalid face {fi} at {path}").into());
        }
        counts.push(i32::try_from(f.verts.len())?);
        for (i, &v) in f.verts.iter().enumerate() {
            indices.push(i32::try_from(v)?);
            if has_uv {
                uvs.push(f.uvs.get(i).copied().unwrap_or_default().into());
            }
            if has_colors {
                let [r, g, b, a] = f.colors.get(i).copied().unwrap_or([1.; 4]);
                colors.push([r, g, b].map(srgb_to_linear).into());
                alpha.push(a);
            }
        }
        if !mesh.materials.is_empty() {
            subsets
                .entry(f.mat_id)
                .or_default()
                .push(i32::try_from(fi)?);
        }
    }
    let bounds = mesh.aabb();
    let extent = [bounds.min, bounds.max].map(|v| gf::Vec3f::from(v.to_array().map(|x| x as f32)));
    attr(
        data,
        path,
        "extent",
        "float3[]",
        Value::Vec3fVec(extent.into()),
    )?;
    attr(data, path, "points", "point3f[]", Value::Vec3fVec(points))?;
    attr(
        data,
        path,
        "faceVertexCounts",
        "int[]",
        Value::IntVec(counts),
    )?;
    attr(
        data,
        path,
        "faceVertexIndices",
        "int[]",
        Value::IntVec(indices),
    )?;
    attr(data, path, "subdivisionScheme", "token", token("none"))?;
    if has_uv {
        attr(
            data,
            path,
            "primvars:st",
            "texCoord2f[]",
            Value::Vec2fVec(uvs),
        )?;
    }
    if has_colors {
        attr(
            data,
            path,
            "primvars:displayColor",
            "color3f[]",
            Value::Vec3fVec(colors),
        )?;
        attr(
            data,
            path,
            "primvars:displayOpacity",
            "float[]",
            Value::FloatVec(alpha),
        )?;
    }
    if mesh.materials.iter().any(|m| m.double_sided) {
        attr(data, path, "doubleSided", "bool", Value::Bool(true))?;
    }
    let multi = subsets.len() > 1;
    for (id, faces) in subsets {
        let material = mesh
            .materials
            .get(id as usize)
            .ok_or("invalid face material index")?;
        let target = if multi {
            let subset = format!("{path}/Faces_{id}");
            define(data, &subset, "GeomSubset")?;
            attr(data, &subset, "elementType", "token", token("face"))?;
            attr(data, &subset, "familyName", "token", token("materialBind"))?;
            attr(data, &subset, "indices", "int[]", Value::IntVec(faces))?;
            subset
        } else {
            path.to_string()
        };
        if let Some(directory) = directory {
            let path = format!("{path}/Material_{id}");
            write_material(data, &path, material, asset, directory)?;
            bind_material(data, &target, &path)?;
        }
    }
    Ok(())
}

fn write_material(
    data: &mut sdf::Data,
    path: &str,
    m: &Material,
    asset: &mut UsdAsset,
    directory: &str,
) -> Result<()> {
    define(data, path, "Material")?;
    data.set_field(
        &sdf::Path::new(path)?,
        "displayName",
        Value::String(m.name.clone()),
    );
    let shader = format!("{path}/Surface");
    define(data, &shader, "Shader")?;
    attr(
        data,
        &shader,
        "info:id",
        "token",
        token("UsdPreviewSurface"),
    )?;
    let maps = write_maps(data, path, m, asset, directory)?;
    let [r, g, b, a] = m.color;
    if !maps.contains_key(&Channel::Diffuse) {
        attr(
            data,
            &shader,
            "inputs:diffuseColor",
            "color3f",
            Value::Vec3f([r, g, b].map(srgb_to_linear).into()),
        )?;
    }
    if !maps.contains_key(&Channel::Emissive) {
        attr(
            data,
            &shader,
            "inputs:emissiveColor",
            "color3f",
            Value::Vec3f(
                m.emissive
                    .map(|c| srgb_to_linear(c) * m.emissive_strength)
                    .into(),
            ),
        )?;
    }
    for (key, value) in [
        ("metallic", m.metallic),
        ("roughness", m.roughness),
        ("opacity", a),
        ("ior", m.ior),
    ] {
        if maps.keys().any(|c| c.input().0 == key) {
            continue;
        }
        attr(
            data,
            &shader,
            &format!("inputs:{key}"),
            "float",
            Value::Float(value),
        )?;
    }
    let output = sdf::Path::new(&format!("{shader}.outputs:surface"))?;
    sdf::AttributeSpec::new(data, output.clone(), "token", Varying, false)?;
    sdf::AttributeSpec::new(
        data,
        format!("{path}.outputs:surface"),
        "token",
        Varying,
        false,
    )?
    .set(
        "connectionPaths",
        Value::PathListOp(sdf::PathListOp::explicit([output])),
    );
    Ok(())
}

fn bind_material(data: &mut sdf::Data, target: &str, path: &str) -> Result<()> {
    data.set_field(
        &sdf::Path::new(target)?,
        "apiSchemas",
        Value::TokenListOp(sdf::TokenListOp::prepended(["MaterialBindingAPI".into()])),
    );
    sdf::RelationshipSpec::new(data, format!("{target}.material:binding"), Uniform, false)?.set(
        "targetPaths",
        Value::PathListOp(sdf::PathListOp::explicit([sdf::Path::new(path)?])),
    );
    Ok(())
}

fn connect(data: &mut sdf::Data, input: String, ty: &str, output: String) -> Result<()> {
    sdf::AttributeSpec::new(data, input, ty, Varying, false)?.set(
        "connectionPaths",
        Value::PathListOp(sdf::PathListOp::explicit([sdf::Path::new(&output)?])),
    );
    Ok(())
}

fn write_maps(
    data: &mut sdf::Data,
    path: &str,
    m: &Material,
    asset: &mut UsdAsset,
    directory: &str,
) -> Result<BTreeMap<Channel, TextureMap>> {
    let mut maps = m.usd_maps.clone();
    for (channel, image) in [
        (Channel::Diffuse, &m.base_color_tex),
        (Channel::Emissive, &m.emissive_tex),
    ] {
        if let Some(image) = image {
            maps.entry(channel).or_insert_with(|| {
                let mut map = TextureMap::new(image.clone(), channel);
                if channel == Channel::Diffuse {
                    map.tint([m.color[0], m.color[1], m.color[2]], 1.);
                } else {
                    map.tint(m.emissive, m.emissive_strength);
                }
                map
            });
        }
    }
    if maps.is_empty() {
        return Ok(maps);
    }
    let st = format!("{path}/St");
    define(data, &st, "Shader")?;
    attr(
        data,
        &st,
        "info:id",
        "token",
        token("UsdPrimvarReader_float2"),
    )?;
    attr(data, &st, "inputs:varname", "token", token("st"))?;
    sdf::AttributeSpec::new(
        data,
        format!("{st}.outputs:result"),
        "float2",
        Varying,
        false,
    )?;
    for (&channel, map) in &maps {
        map.validate(channel)?;
        let (key, ty) = channel.input();
        let texture = format!("{path}/Texture_{key}");
        let image = super::texture::image(&map.image.name, std::sync::Arc::clone(&map.image.data))?;
        let file = asset.add_file(
            directory,
            if image.mime == "image/png" {
                "png"
            } else {
                "jpg"
            },
            image.data,
        )?;
        let relative = file.strip_prefix("parts/").unwrap_or(&file);
        define(data, &texture, "Shader")?;
        attr(data, &texture, "info:id", "token", token("UsdUVTexture"))?;
        attr(
            data,
            &texture,
            "inputs:file",
            "asset",
            Value::AssetPath(sdf::AssetPath::new(format!("./{relative}"))),
        )?;
        for (name, value) in [
            ("inputs:sourceColorSpace", &map.color_space),
            ("inputs:wrapS", &map.wrap_s),
            ("inputs:wrapT", &map.wrap_t),
            ("scenelab:filter", &map.filter),
        ] {
            attr(data, &texture, name, "token", token(value))?;
        }
        attr(
            data,
            &texture,
            "inputs:scale",
            "float4",
            Value::Vec4f(map.scale.into()),
        )?;
        attr(
            data,
            &texture,
            "inputs:bias",
            "float4",
            Value::Vec4f(map.bias.into()),
        )?;
        connect(
            data,
            format!("{texture}.inputs:st"),
            "float2",
            format!("{st}.outputs:result"),
        )?;
        let output = format!("{texture}.outputs:{}", map.output);
        sdf::AttributeSpec::new(
            data,
            output.clone(),
            if ty == "float" { "float" } else { "float3" },
            Varying,
            false,
        )?;
        connect(data, format!("{path}/Surface.inputs:{key}"), ty, output)?;
    }
    Ok(maps)
}

/// Encode a mesh in metres in the caller's coordinate frame. Preserve UVs and
/// GeomSubsets but leave material bindings for the composing layer.
pub fn geometry_layer(mesh: &PolyMesh, y_up: bool) -> std::result::Result<Vec<u8>, String> {
    let mut data = layer(Unit::Meter, "Part");
    if y_up {
        data.set_field(&sdf::Path::abs_root(), "upAxis", token("Y"));
    }
    write_mesh(&mut data, "/Part", mesh, &mut UsdAsset::default(), None)
        .and_then(|_| serialize(&data, "usdc"))
        .map_err(|e| format!("USD geometry: {e}"))
}

/// A referenceable UsdPreviewSurface material plus its relative texture files.
pub fn material_layer(material: &Material) -> std::result::Result<UsdAsset, String> {
    let mut asset = UsdAsset::default();
    let mut data = sdf::Data::rooted();
    data.set_field(&sdf::Path::abs_root(), "defaultPrim", token("Material"));
    write_material(&mut data, "/Material", material, &mut asset, "textures/")
        .map_err(|e| format!("USD material: {e}"))?;
    asset.layer = serialize(&data, "usda").map_err(|e| format!("USD material: {e}"))?;
    Ok(asset)
}
