#![cfg(feature = "usd")]

use sculta_core::{
    export::{export_mesh_bytes, validate_export_path},
    import::import_mesh_bytes,
    instancing::Trs,
    primitives::make_box,
    usd::read_usd_parts,
    Material, MeshInvariants, Scene, Unit,
};
use std::path::Path;

#[test]
fn round_trip_scenes_and_packages_in_memory() {
    let mut scene = Scene::new();
    scene.unit = Unit::Millimeter;
    let mut block = make_box(30., 20., 10., 1);
    block.materials = vec![
        Material {
            name: "red paint".into(),
            color: [0.8, 0.2, 0.3, 0.7],
            metallic: 0.6,
            ..Default::default()
        },
        Material {
            name: "ceramic".into(),
            roughness: 0.23,
            ..Default::default()
        },
    ];
    block.faces[0].mat_id = 1;
    block.faces[0].uvs = vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    block.faces[0].colors = vec![[0.6, 0.8, 0.2, 0.5]; 4];
    scene.set_part("panel", block.clone()).unwrap();
    scene.set_part_group("panel", "kit/frame").unwrap();
    scene
        .add_instances(
            "clip",
            make_box(2., 2., 2., 2),
            vec![Trs {
                translation: [20., 0., 0.],
                ..Trs::IDENTITY
            }],
            None,
        )
        .unwrap();
    for ext in ["usda", "usd", "usdc", "usdz"] {
        let path = format!("asset.{ext}");
        validate_export_path(Path::new(&path), true).unwrap();
        validate_export_path(Path::new(&path), false).unwrap();
        let data = scene
            .export_scene_bytes(&format!(".{}", ext.to_uppercase()))
            .unwrap();
        match ext {
            "usda" => {
                let text = std::str::from_utf8(&data).unwrap();
                for s in [
                    "#usda 1.0",
                    "defaultPrim = \"World\"",
                    "metersPerUnit = 0.001",
                    "upAxis = \"Z\"",
                    "subdivisionScheme = \"none\"",
                    "UsdPreviewSurface",
                    "MaterialBindingAPI",
                    "GeomSubset",
                ] {
                    assert!(text.contains(s), "{s}");
                }
            }
            "usdz" => {
                assert!(data.starts_with(b"PK\x03\x04"));
                assert_eq!(&data[8..10], &[0, 0]);
                let offset = 30
                    + u16::from_le_bytes([data[26], data[27]]) as usize
                    + u16::from_le_bytes([data[28], data[29]]) as usize;
                assert_eq!(offset % 64, 0);
                assert!(data[offset..].starts_with(b"PXR-USDC"));
            }
            _ => assert!(data.starts_with(b"PXR-USDC")),
        }
        let mut dest = Scene::new();
        dest.unit = Unit::Centimeter;
        dest.allow_fs_import = false;
        dest.insert_asset(&path, data);
        let names = dest.import_scene(&path, None).unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(dest.part_group("panel"), Some("kit/frame"));
        let m = dest.get_part("panel").unwrap();
        assert!(MeshInvariants::compute(m).watertight);
        assert!((m.signed_volume() - 6.).abs() < 1e-8);
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.faces[0].uvs, block.faces[0].uvs);
        assert!((m.faces[0].colors[0][0] - 0.6).abs() < 1e-5);
        let a = &m.materials[m.faces[0].mat_id as usize];
        let b = &m.materials[m.faces[1].mat_id as usize];
        assert_eq!(a.name, "ceramic");
        assert_eq!(a.roughness, 0.23);
        assert_eq!(b.name, "red paint");
        assert!((b.color[0] - 0.8).abs() < 1e-5);
        assert_eq!(b.color[3], 0.7);
        assert_eq!(b.metallic, 0.6);
        let merged = dest.load_asset_mesh_with_opts(&path, None).unwrap();
        assert!((merged.aabb().max.x - 2.1).abs() < 1e-8);
        let bytes = export_mesh_bytes(&block, ext).unwrap();
        assert_eq!(import_mesh_bytes(&bytes, ext).unwrap().verts.len(), 8);
    }
}

#[test]
fn composed_transform_visibility_orientation_and_indexed_primvars() {
    let layer = br#"#usda 1.0
def Xform "Rig" {
    double3 xformOp:translate = (100, 200, 300)
    uniform token[] xformOpOrder = ["xformOp:translate"]
    def Mesh "Door" {
        float3 xformOp:scale = (-2, 1, 1)
        uniform token[] xformOpOrder = ["xformOp:scale"]
        point3f[] points = [(0,0,0), (50,0,0), (0,100,0)]
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0,1,2]
        texCoord2f[] primvars:st = [(0,0), (1,1)] (
            interpolation = "vertex"
        )
        int[] primvars:st:indices = [0,1,1]
    }
    def Cube "Hidden" {
        token visibility = "invisible"
    }
}
"#;
    let parts = read_usd_parts(layer, None).unwrap();
    assert_eq!(parts.len(), 1);
    let (name, group, m) = &parts[0];
    assert_eq!((name.as_str(), group.as_str()), ("Door", "Rig"));
    assert_eq!(m.verts[0].to_array(), [1., -3., 2.]);
    assert_eq!(m.verts[1].to_array(), [0., -3., 2.]);
    assert_eq!(&m.faces[0].verts[..], &[2, 1, 0]);
    assert_eq!(m.faces[0].uvs, [[1., 1.], [1., 1.], [0., 0.]]);
    let raw = read_usd_parts(layer, Some(false)).unwrap();
    assert_eq!(raw[0].2.verts[0].to_array(), [1., 2., 3.]);
}

#[test]
fn invalid_topology_and_unresolved_references_are_errors() {
    let bad = br#"#usda 1.0
def Mesh "Bad" {
    point3f[] points = [(0,0,0),(1,0,0),(0,1,0)]
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0,-1,2]
}
"#;
    assert!(read_usd_parts(bad, None)
        .unwrap_err()
        .contains("faceVertexIndices"));
    assert!(read_usd_parts(b"PXR-USDC", None).is_err());
    let mut scene = Scene::new();
    scene.insert_asset("bad.usda", bad.to_vec());
    scene.set_part("kept", make_box(1., 1., 1., 1)).unwrap();
    assert!(scene.import_scene("bad.usda", None).is_err());
    assert_eq!(scene.part_names(), ["kept"]);
}

#[test]
fn disk_layers_resolve_under_root_and_uploads_never_use_disk() {
    let dir = std::env::temp_dir().join(format!("sculta-usd-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    let layer = dir.join("shape.usda");
    std::fs::write(&layer, "#usda 1.0\ndef Cube \"Box\" {}\n").unwrap();
    let root = dir.join("root.usda");
    let sublayer =
        |file: &str| format!("#usda 1.0\n(\n subLayers = [@{file}@]\n)\ndef Cube \"Local\" {{}}\n");
    std::fs::write(&root, sublayer("shape.usda")).unwrap();
    assert_eq!(
        sculta_core::usd::read_usd_parts_file(&root, None)
            .unwrap()
            .len(),
        2
    );
    let outside = sublayer(layer.to_str().unwrap());
    assert!(read_usd_parts(outside.as_bytes(), None).is_err());
    let child = dir.join("nested/root.usda");
    std::fs::write(&child, sublayer("../shape.usda")).unwrap();
    assert!(sculta_core::usd::read_usd_parts_file(&child, None).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_package_layers_and_repeated_names() {
    use openusd::usdz::ArchiveWriter;
    use std::io::Cursor;
    let mut pkg = ArchiveWriter::new(Cursor::new(Vec::new()));
    pkg.add_layer(
        "root.usda",
        br#"#usda 1.0
(
    metersPerUnit = 1
    upAxis = "Z"
)
def Xform "ShelfA" (
    references = @./assets/item.usda@
) {}
def Xform "ShelfB" (
    references = @./assets/item.usda@
) {
    double3 xformOp:translate = (4,0,0)
    uniform token[] xformOpOrder = ["xformOp:translate"]
}
"#,
    )
    .unwrap();
    pkg.add_layer(
        "assets/item.usda",
        br#"#usda 1.0
(
    defaultPrim = "Item"
)
def Xform "Item" {
    def Cube "Body" {}
}
"#,
    )
    .unwrap();
    let parts = read_usd_parts(&pkg.finish().unwrap().into_inner(), None).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!((&*parts[0].0, &*parts[0].1), ("Body", "ShelfA"));
    assert_eq!((&*parts[1].0, &*parts[1].1), ("Body_2", "ShelfB"));
    assert_eq!(parts[1].2.aabb().max.x, 5.);
}

#[test]
fn names_are_safe_and_distinct_on_export() {
    let mut scene = Scene::new();
    for name in ["part-one", "part_one", "2 hands"] {
        scene.set_part(name, make_box(1., 1., 1., 0)).unwrap();
    }
    let bytes = scene.export_scene_bytes("usda").unwrap();
    let parts = read_usd_parts(&bytes, None).unwrap();
    let names: Vec<_> = parts.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(names, ["_2_hands", "part_one", "part_one_2"]);
}

#[test]
fn assembly_writes_never_replace_a_component_used_by_another_layout() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("sculta-components-{}", std::process::id()));
    let mut scene = Scene::new();
    scene.set_part("shelf", make_box(1., 0.4, 0.02, 0)).unwrap();
    let first = scene.export_usd_asset("usda", true).unwrap();
    first.write_to(&dir.join("first.assembly.usda")).unwrap();
    scene.set_part("shelf", make_box(1., 0.3, 0.02, 0)).unwrap();
    scene
        .export_scene_path(&dir.join("second.assembly.usda"))
        .unwrap();
    assert_eq!(fs::read_dir(dir.join("parts")).unwrap().count(), 2);
    let part = dir.join(first.files().keys().next().unwrap());
    fs::write(&part, b"manually edited").unwrap();
    let third = dir.join("third.assembly.usda");
    assert!(first.write_to(&third).is_err());
    assert!(!third.exists());
    assert_eq!(fs::read(part).unwrap(), b"manually edited");
    assert!(validate_export_path(&third, false).is_err());
    #[cfg(unix)]
    {
        fs::rename(dir.join("parts"), dir.join("kept")).unwrap();
        std::os::unix::fs::symlink(dir.join("kept"), dir.join("parts")).unwrap();
        assert!(first.write_to(&third).unwrap_err().contains("symlink"));
    }
    fs::remove_dir_all(dir).unwrap();
}
