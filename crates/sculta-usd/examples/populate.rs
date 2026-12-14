//! Place six product cartons on a shelf after selecting and rotating a fixture.
use sculta_usd::{fixtures, Asset, Catalog, ExportProfile, Model, Placement, Result};

fn main() -> Result<()> {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/populated".into());
    let mut scene = Catalog::new(ExportProfile::YUpMeters);
    scene.add(&fixtures::shelving()?)?;
    scene.add(
        &Asset::new("Carton")
            .category("product")
            .kind("carton")
            .model(Model::script(
                r#"units("mm")
pack = box(90,85,180,z0=0) | bevel(all,2,segs=2)
  | mat("Kraft",color=(0.8,0.57,0.34),roughness=0.8)"#,
                &Default::default(),
            )?),
    )?;

    let yaw = 90.;
    scene.place(
        Placement::new("Bay", "Gondola", [2., 0., 1.])
            .select("shelves", "n3")
            .select("width", "w900")
            .select("finish", "graphite")
            .yaw(yaw),
    )?;
    let shelf = scene.layout().anchor("Bay", "Shelf_1")?;
    for i in 0..6 {
        let center = shelf.point([(i as f64 - 2.5) * 0.115, -0.15], 0.)?;
        scene.place(Placement::new(&format!("Pack_{i}"), "Carton", center).yaw(yaw))?;
    }
    scene.build()?.write_with_package(dir)
}
