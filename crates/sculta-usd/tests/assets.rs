#![expect(
    clippy::panic_in_result_fn,
    reason = "Test assertions report failures while setup errors propagate with ?"
)]

use sculta_core::{
    primitives::make_box,
    usd::{read_usd_parts, read_usd_parts_file, read_usd_parts_in},
};
use sculta_usd::{
    fixtures, reference, Anchor, Asset, Catalog,
    ExportProfile::{YUpMeters, ZUpMeters},
    Layout, Manifest, Model, Origin, Placement, Result, Trs, Unit, Vec3,
};
use std::{fs, sync::Arc};

fn close(a: [f64; 3], b: [f64; 3]) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6),
        "{a:?} != {b:?}"
    );
}

fn block() -> Result<Model> {
    Model::script(
        "units(\"mm\")\nbase = box(1200,400,100,at=(17,-25,220)) | mat(\"Paint\",color=(0.2,0.3,0.4))",
        &Default::default(),
    )?.top_surface("Shelf", "base")
}

#[test]
fn normalization_and_off_center_mesh_roundtrip() -> Result<()> {
    for profile in [YUpMeters, ZUpMeters] {
        let asset = Asset::new("Display").model(block()?).preview(None);
        let (files, m) = asset.build(profile)?;
        let info = m.model(&Default::default())?;
        close(info.anchors["FloorContact"].center, [0.; 3]);
        let top = if profile == YUpMeters {
            [0., 0.1, 0.]
        } else {
            [0., 0., 0.1]
        };
        close(info.anchors["Shelf"].center, top);
        let parts = read_usd_parts(&files.usdz()?, None).expect("USDZ round trip");
        assert_eq!(parts.len(), 1);
        close(parts[0].2.aabb().min.to_array(), [-0.6, -0.2, 0.]);
        close(parts[0].2.aabb().max.to_array(), [0.6, 0.2, 0.1]);
        assert!(parts[0].2.materials.iter().any(|m| m.name == "Paint"));
        let m: Manifest = serde_json::from_slice(&files.files()["manifest.json"])?;
        close(m.models[0].anchors["Shelf"].center, top);
    }
    Ok(())
}

#[test]
fn transformed_prototypes_share_geometry_and_keep_origin() -> Result<()> {
    let mut mesh = make_box(100., 50., 20., 0);
    for v in &mut mesh.verts {
        v.x += 100.;
    }
    let mesh = Arc::new(mesh);
    let pose = Trs::from_translation_rot_deg_scale(
        Vec3::new(0., 100., 300.),
        Vec3::new(0., 0., 90.),
        Vec3::new(2., 3., 1.),
    );
    let model = Model::new(Unit::Millimeter)
        .place("Group/A", Arc::clone(&mesh), pose)
        .place("Group/B", mesh, Trs::IDENTITY);
    let (a, m) = Asset::new("Pair")
        .origin(Origin::AsAuthored)
        .preview(None)
        .model(model)
        .build(YUpMeters)?;
    let info = &m.models[0];
    assert_eq!(info.parts["Group/A"], info.parts["Group/B"]);
    let parts = read_usd_parts(&a.usdz()?, None).expect("read transformed prototype");
    let (_, _, part) = parts
        .iter()
        .find(|(name, _, _)| name == "A")
        .expect("rotated part");
    close(part.aabb().center().to_array(), [0., 0.3, 0.3]);
    close(part.aabb().size().to_array(), [0.15, 0.2, 0.02]);
    Ok(())
}

#[test]
fn variants_drive_world_space_placement() -> Result<()> {
    let shelf = |levels| {
        fixtures::Shelving {
            levels,
            ..Default::default()
        }
        .model()
    };
    let asset = Asset::new("Bay")
        .preview(None)
        .variant([("levels", "one")], shelf(1)?)
        .variant([("levels", "three")], shelf(3)?);
    let mut catalog = Catalog::new(YUpMeters);
    catalog.add(&asset)?;
    catalog.place(Placement::new("Short", "Bay", [0.; 3]))?;
    catalog.place(
        Placement::new("Tall", "Bay", [1., 0., 2.])
            .yaw(90.)
            .select("levels", "three"),
    )?;
    assert!(catalog.layout().anchor("Short", "Shelf_2").is_err());
    let top = catalog.layout().anchor("Tall", "Shelf_2")?;
    close(top.center, [0.975, 1.112, 2.]);
    close(top.point([0.1, 0.2], 0.01)?, [0.775, 1.122, 1.9]);
    assert!(top.point([0., 0.4], 0.).is_err());
    assert!(catalog
        .place(Placement::new("Tall", "Bay", [0.; 3]))
        .is_err());
    assert!(catalog
        .place(Placement::new("Bad", "Bay", [0.; 3]).select("levels", "seven"))
        .is_err());
    Ok(())
}

#[test]
fn catalog_round_trip_shared_materials_and_scoped_import() -> Result<()> {
    let mut catalog = Catalog::new(YUpMeters);
    for name in ["Display", "Counter"] {
        catalog.add(&Asset::new(name).model(block()?).preview(None))?;
        catalog.place(Placement::new(name, name, [1., 0., 2.]))?;
    }
    let a = catalog.build()?;
    assert_eq!(
        a.files()
            .keys()
            .filter(|k| k.starts_with("materials/"))
            .count(),
        1
    );
    let dir = std::env::temp_dir().join(format!("sculta-catalog-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = (|| -> Result<()> {
        a.write_with_package(&dir)?;
        let path = dir.join("assets/Display/asset.usda");
        assert!(read_usd_parts_in(&path, &dir.join("assets/Counter"), None).is_err());
        let parts = read_usd_parts_in(&path, &dir, None).expect("shared material import");
        assert!(parts[0].2.materials.iter().any(|m| m.name == "Paint"));
        let index = dir.join("catalog.json");
        let original = fs::read(dir.join("world.usdz"))?;
        Layout::repackage(&index)?;
        assert_eq!(fs::read(dir.join("world.usdz"))?, original);
        let mut layout = Layout::from_catalog(&index)?;
        assert_eq!(
            layout.layer()?.as_bytes(),
            &**a.files().get("world.usda").expect("layer")
        );
        layout.place(Placement::new("Extra", "Counter", [3., 0., 0.]).editable())?;
        layout.write_to(&dir)?;
        assert!(fs::read_to_string(dir.join("world.usda"))?.contains("instanceable = false"));
        let mut legacy = Layout::new(YUpMeters);
        fs::write(
            dir.join("legacy.usda"),
            r#"#usda 1.0
(
    defaultPrim = "Old"
)
def Xform "Old" {
    double3 xformOp:translate = (0,0,500)
    uniform token[] xformOpOrder = ["xformOp:translate"]
    def Mesh "Face" {
        point3f[] points = [(0,0,0),(1000,0,0),(0,1000,0)]
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0,1,2]
    }
}
"#,
        )?;
        legacy.reference("Old", "legacy.usda", ZUpMeters, Unit::Millimeter)?;
        legacy.place(Placement::new("Item", "Old", [1., 2., 3.]))?;
        legacy.write_to(&dir)?;
        let parts = read_usd_parts_file(&dir.join("world.usda"), None).expect("legacy");
        close(parts[0].2.aabb().min.to_array(), [1., -3., 2.5]);
        close(parts[0].2.aabb().max.to_array(), [2., -2., 2.5]);
        Ok(())
    })();
    fs::remove_dir_all(dir)?;
    result
}

#[test]
fn reject_invalid_assets_and_references() -> Result<()> {
    let mut layout = Layout::new(YUpMeters);
    for path in [
        "../other.usda",
        "/tmp/other.usda",
        "a@b.usda",
        "a\\b.usda",
        "test.obj",
    ] {
        assert!(layout
            .reference("Unsafe", path, YUpMeters, Unit::Meter)
            .is_err());
    }
    assert!(Asset::new("1bad").model(block()?).build(YUpMeters).is_err());
    assert!(Asset::new("A")
        .model(block()?.anchor(Anchor::point("Shelf", [0.; 3])))
        .build(YUpMeters)
        .is_err());
    assert!(Asset::new("A")
        .variant([("width", "w1"), ("back", "b1")], block()?)
        .variant([("width", "w2"), ("back", "b2")], block()?)
        .build(YUpMeters)
        .is_err());
    assert!(Asset::new("A")
        .variant([("width", "a"), ("width", "b")], block()?)
        .build(YUpMeters)
        .is_err());
    Ok(())
}

#[test]
fn calibrated_stand_from_the_reference_sheet() -> Result<()> {
    let image = include_bytes!("../../../output/fruit-stand/reference/empty-views.png");
    let mut estimate = reference::measure_stand(image, 1250., Some([113, 88, 546, 345]))?;
    assert_eq!(estimate.rows, 4);
    assert_eq!(estimate.height_mm, 790.);
    estimate.height_mm = 850.;
    let (files, manifest) = estimate.asset(None)?.preview(None).build(YUpMeters)?;
    assert_eq!(manifest.models[0].parts.len(), 38);
    close(
        manifest.models[0].anchors["ProductSurface"].center,
        [0., 0.819, 0.],
    );
    assert!(files.files().contains_key("source/source.sculta"));
    assert!(reference::measure_stand(image, 1250., Some([u32::MAX, 0, 128, 128])).is_err());
    Ok(())
}

#[test]
fn textured_finish_on_plain_mesh_has_uvs() -> Result<()> {
    let bytes = include_bytes!("../../../output/fruit-stand/materials/honey-oak.png");
    let wood = sculta_usd::Material {
        name: "Wood".into(),
        base_color_tex: Some(
            sculta_usd::texture_from_bytes("wood", bytes.as_slice().into()).expect("PNG"),
        ),
        ..Default::default()
    };
    let (a, m) = Asset::new("Counter")
        .model(block()?)
        .preview(None)
        .finish("oak", "Paint", wood)
        .build(YUpMeters)?;
    let file = &m.models[0].parts["base"];
    let parts = read_usd_parts(&a.files()[file], None).expect("standalone geometry");
    assert!(parts[0]
        .2
        .faces
        .iter()
        .all(|face| face.uvs.len() == face.verts.len()));
    assert_eq!(a.files().keys().filter(|k| k.ends_with(".png")).count(), 1);
    Ok(())
}
