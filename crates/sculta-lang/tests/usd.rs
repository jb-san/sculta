#![cfg(feature = "usd")]

use sculta_core::{MeshInvariants, Scene};
use sculta_lang::{eval_script, Dialect};

#[test]
fn edit_a_named_part_and_reexport_the_assembly() {
    let mut scene = Scene::new();
    scene.allow_fs_import = false;
    scene.strict_manifold = true;
    eval_script(
        &mut scene,
        Dialect::Pipe,
        r#"units("mm")
plate = box(40, 30, 5)
pin = cyl(1, 10, at=(30,0,0))"#,
    )
    .unwrap();
    let mut edited = Scene::new();
    edited.allow_fs_import = false;
    edited.strict_manifold = true;
    edited.insert_asset("kit.usdz", scene.export_scene_bytes("usdz").unwrap());
    eval_script(
        &mut edited,
        Dialect::Pipe,
        r#"units("mm")
load_scene("kit.usdz")
plate = plate | cut(cyl(2, 8))"#,
    )
    .unwrap();
    let data = edited.export_scene_bytes("usdc").unwrap();
    let mut loaded = Scene::new();
    loaded.insert_asset("edited.usdc", data);
    eval_script(
        &mut loaded,
        Dialect::Pipe,
        r#"units("mm")
assembly = load("edited.usdc")"#,
    )
    .unwrap();
    let inv = MeshInvariants::compute(loaded.get_part("assembly").unwrap());
    assert!(inv.watertight);
    assert_eq!(inv.components, 2);
    assert!(inv.signed_volume > 5900. && inv.signed_volume < 6000.);
}

#[test]
fn strict_scene_load_rolls_back_if_a_later_prim_is_open() {
    let mut s = Scene::new();
    s.strict_manifold = true;
    s.insert_asset(
        "open.usda",
        br#"#usda 1.0
def Cube "Body" {}
def Mesh "Badge" {
    point3f[] points = [(0,0,0),(1,0,0),(0,1,0)]
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0,1,2]
}
"#
        .to_vec(),
    );
    eval_script(&mut s, Dialect::Pipe, "keep = box(1,1,1)").unwrap();
    assert!(eval_script(&mut s, Dialect::Pipe, r#"load_scene("open.usda")"#).is_err());
    assert_eq!(s.part_names(), ["keep"]);
    s.strict_manifold = false;
    eval_script(&mut s, Dialect::Pipe, r#"load_scene("open.usda")"#).unwrap();
    assert_eq!(s.get_part("Badge").unwrap().faces.len(), 1);
}

fn build(script: &str) -> Scene {
    let mut scene = Scene::new();
    scene.strict_manifold = true;
    scene.allow_fs_import = false;
    eval_script(&mut scene, Dialect::Pipe, script).expect("fixture should build");
    scene
}

#[test]
fn grocery_layouts_share_components_after_relocation() {
    use std::fs;
    let scene = build(include_str!(
        "../../../examples/grocery-fixture/fixture.sculta"
    ));
    let asset = scene.export_usd_asset("usda", true).unwrap();
    let text = std::str::from_utf8(asset.layer()).unwrap();
    assert_eq!(text.matches("prepend references").count(), 11);
    assert_eq!(text.matches("parts/shelf-").count(), 4);
    assert!(!text.contains("points ="));
    assert_eq!(asset.files().len(), 6);
    let work = std::env::temp_dir().join(format!("sculta-layouts-{}", std::process::id()));
    let dir = work.join("original");
    let base = dir.join("fixture.assembly.usda");
    scene.export_scene_path(&base).unwrap();
    scene.export_scene_path(&base).unwrap();
    assert_eq!(fs::read_dir(dir.join("parts")).unwrap().count(), 6);
    for path in asset.files().keys() {
        let mut single = Scene::new();
        single
            .import_scene(dir.join(path).to_str().unwrap(), None)
            .unwrap();
        assert_eq!(single.part_names(), ["Part"]);
    }
    let replacement = build(include_str!(
        "../../../examples/grocery-fixture/shallow.sculta"
    ));
    replacement.export(&dir.join("shallow.usdc"), None).unwrap();
    fs::write(
        dir.join("three-shelf.usda"),
        include_str!("../../../examples/grocery-fixture/three-shelf.usda"),
    )
    .unwrap();
    let moved = work.join("moved");
    fs::rename(dir, &moved).unwrap();
    for (file, n) in [("fixture.assembly.usda", 11), ("three-shelf.usda", 10)] {
        let mut dest = Scene::new();
        dest.strict_manifold = true;
        dest.unit = sculta_core::Unit::Millimeter;
        assert_eq!(
            dest.import_scene(moved.join(file).to_str().unwrap(), None)
                .unwrap()
                .len(),
            n
        );
        assert_eq!(dest.part_group("skirt"), Some("Base"));
        assert_eq!(dest.part_group("back"), Some("Frame"));
        assert_eq!(dest.get_part("shelf_1").is_ok(), n == 11);
        let shelf = dest.get_part("shelf_3").unwrap();
        assert!((shelf.aabb().max.y - 250.).abs() < 1e-8);
        let (depth, z) = if n == 11 {
            (450., 1190.)
        } else {
            (300., 1015.)
        };
        assert!((shelf.aabb().size().y - depth).abs() < 1e-8);
        assert!((dest.get_part("shelf_2").unwrap().aabb().center().z - z).abs() < 1e-8);
    }
    fs::remove_dir_all(work).unwrap();
}

const IMAGE: &[u8] = include_bytes!("../../../assets/launch/01_steel_flange.png");

#[test]
fn textured_references_keep_maps_samplers_and_uvs() {
    use sculta_core::usd::Channel;
    let mut src = build("");
    src.insert_asset("sign.png", IMAGE.to_vec());
    eval_script(&mut src,Dialect::Pipe,r#"
_panel = box(1,0.1,2) | mat("Sign",texture="sign.png",projection="front",unlit=true,filter="nearest",emissive_strength=2)
inst(_panel,at=[(1,2,3),(4,5,6)],name="panel",rot=(0,0,90),scale=2)
back = box(2,0.1,1) | mat("Oak",texture="sign.png",roughness_map="sign.png",normal_map="sign.png",metallic_map="sign.png",opacity_map="sign.png",occlusion_map="sign.png",wrap="mirror",faces="front")
"#).unwrap();
    assert!(src
        .export_scene_bytes("usdc")
        .unwrap_err()
        .to_string()
        .contains(".usdz"));
    for (ext, assembly) in [
        ("usda", false),
        ("usdc", false),
        ("usda", true),
        ("usdc", true),
        ("usdz", false),
        ("usdz", true),
    ] {
        let asset = src.export_usd_asset(ext, assembly).unwrap();
        let mut dest = Scene::new();
        if ext == "usdz" {
            dest.allow_fs_import = false;
            dest.insert_asset("kit.usdz", asset.into_bytes().unwrap());
            dest.import_scene("kit.usdz", None).unwrap();
        } else {
            let work = std::env::temp_dir().join(format!("sculta-maps-{}", std::process::id()));
            let tmp = work.join("original");
            let path = format!("sign.{ext}");
            asset.write_to(&tmp.join(&path)).unwrap();
            assert_eq!(asset.files().len(), if assembly { 3 } else { 1 });
            assert_eq!(
                asset.files().keys().filter(|s| s.ends_with(".png")).count(),
                1
            );
            let dir = work.join("moved");
            std::fs::rename(tmp, &dir).unwrap();
            dest.import_scene(dir.join(&path).to_str().unwrap(), None)
                .unwrap();
            let texture = asset.files().keys().find(|k| k.ends_with(".png")).unwrap();
            std::fs::remove_file(dir.join(texture)).unwrap();
            assert!(Scene::new()
                .import_scene(dir.join(path).to_str().unwrap(), None)
                .is_err());
            std::fs::remove_dir_all(work).unwrap();
        }
        let sign = dest.get_part("panel_1").unwrap();
        assert!((sign.aabb().center().z - 6.).abs() < 1e-6);
        assert!((sign.aabb().size().y - 2.).abs() < 1e-6);
        let material = &sign.materials[0];
        assert_eq!(&material.color[..3], &[0.; 3]);
        let map = &material.usd_maps[&Channel::Emissive];
        assert_eq!(&*map.image.data, IMAGE);
        assert_eq!(map.scale, [2., 2., 2., 1.]);
        assert_eq!(map.filter, "nearest");
        assert_eq!(map.color_space, "sRGB");
        assert_eq!(map.wrap_s, "clamp");
        let back = dest.get_part("back").unwrap();
        let material = back.materials.iter().find(|m| m.name == "Oak").unwrap();
        assert_eq!(material.usd_maps.len(), 6);
        let normal = &material.usd_maps[&Channel::Normal];
        assert_eq!(normal.bias, [-1., -1., -1., 0.]);
        assert_eq!(normal.color_space, "raw");
        assert_eq!(normal.wrap_t, "mirror");
        assert!(back.faces.iter().any(|f| f.uvs.contains(&[1., 1.])));
        let glb = dest.export_scene_glb_bytes(true).unwrap();
        assert!(glb.windows(IMAGE.len()).any(|data| data == IMAGE));
    }
}

#[test]
fn image_access_and_mapping_errors_are_explicit() {
    let mut scene = build("");
    scene.insert_asset("good.png", IMAGE.to_vec());
    scene.insert_asset("bad.png", b"not an image".to_vec());
    for input in [
        r#"texture="bad.png""#,
        r#"texture="good.png",projection="uv""#,
        r#"texture="good.png",wrap="bogus""#,
        r#"texture="good.png",faces="missing""#,
        r#"texture="Cargo.toml""#,
        "unlit=true",
    ] {
        let code = format!("panel = box(1,1,1) | mat(\"Test\",{input})");
        assert!(
            eval_script(&mut scene, Dialect::Pipe, &code).is_err(),
            "{input}"
        );
        assert!(scene.part_names().is_empty());
    }
}

#[test]
fn material_samples_a_selected_region_of_an_image() {
    use sculta_core::usd::read_usd_parts;
    let mut scene = build("");
    scene.insert_asset("timber.png", IMAGE.to_vec());
    eval_script(
        &mut scene,
        Dialect::Pipe,
        r#"plank = box(3,0.2,1) | mat("Oak",texture="timber.png",projection="front",uv_region=[(0.1,0.5),(0.9,0.25)])"#,
    )
    .unwrap();
    let data = scene.export_scene_bytes("assembly.usdz").unwrap();
    let parts = read_usd_parts(&data, None).unwrap();
    let plank = &parts[0].2;
    for face in &plank.faces {
        for (&idx, &[u, v]) in face.verts.iter().zip(&face.uvs) {
            assert_eq!(u, if plank.verts[idx].x < 0. { 0.1 } else { 0.9 });
            assert_eq!(v, if plank.verts[idx].z < 0. { 0.5 } else { 0.25 });
        }
    }
    for bad in ["[(0,0),(0,1)]", "[(0,1)]", "(0,1,1,0)"] {
        let code = format!("p = box(1,1,1) | mat(\"Oak\",texture=\"timber.png\",uv_region={bad})");
        assert!(eval_script(&mut scene, Dialect::Pipe, &code).is_err());
    }
}
