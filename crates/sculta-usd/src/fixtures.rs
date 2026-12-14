//! Reproducible retail assets. Dimensions passed to the recipes are millimetres.
use crate::{Anchor, Asset, Catalog, ExportProfile, Material, Model, Placement};
use anyhow::{ensure, Result};
use std::collections::BTreeMap;

const STAND: &str = include_str!("../templates/stand.sculta");
const SHELF: &str = include_str!("../templates/shelving.sculta");

pub fn fruit_stand(wood: &[u8]) -> Result<Asset> {
    let inputs = BTreeMap::from([("materials/honey-oak.png".into(), wood.into())]);
    let model = Model::script(STAND, &inputs)?
        .top_surface("ProductSurface", "Tray/liner")?
        .anchor(
            Anchor::point("PriceLabel", [0., -615., 785.])
                .role("price_label")
                .rotation([90., 0., 0.]),
        );
    Ok(Asset::new("FruitStand")
        .kind("produce_display")
        .metadata("department", "produce")
        .model(model))
}

#[derive(Clone, Copy, Debug)]
pub struct Shelving {
    pub width: u32,
    pub levels: u32,
    pub depth: u32,
    pub skirt: bool,
    pub slotted_back: bool,
}
impl Default for Shelving {
    fn default() -> Self {
        Self {
            width: 1200,
            levels: 4,
            depth: 450,
            skirt: true,
            slotted_back: false,
        }
    }
}
impl Shelving {
    pub fn model(self) -> Result<Model> {
        ensure!(
            (400..=3600).contains(&self.width)
                && (1..=8).contains(&self.levels)
                && (100..=900).contains(&self.depth),
            "invalid shelving dimensions or count"
        );
        let pitch = if self.levels > 1 {
            (1550 / (self.levels - 1)).min(350)
        } else {
            350
        };
        let mut code = format!(
            "units(\"mm\")\nbay = {}\nheight = 2000\nlevels = {}\npitch = {pitch}\ndepth = {}\n",
            self.width, self.levels, self.depth
        );
        code.push_str(SHELF);
        if !self.skirt {
            code.push_str("\ndel(\"skirt\")\n");
        }
        if self.slotted_back {
            code.push_str("\nback = back | cut(box(12,40,22),at=[((i-3)*45,260,1840) for i in range(7)]) | group(\"Frame\")\n");
        }
        let mut model = Model::script(&code, &BTreeMap::new())?.top_surface("Deck", "Base/deck")?;
        for i in 0..self.levels {
            let part = if self.levels == 1 {
                "shelf".into()
            } else {
                format!("shelf_{i}")
            };
            model = model
                .top_surface(&format!("Shelf_{i}"), &format!("Shelves/{part}"))?
                .anchor(
                    Anchor::point(
                        &format!("Label_{i}"),
                        [0., 250. - self.depth as f64, (400 + i * pitch) as f64],
                    )
                    .role("price_label")
                    .rotation([90., 0., 0.]),
                );
        }
        Ok(model)
    }
}
pub fn shelving() -> Result<Asset> {
    let mut shelf = Asset::new("Gondola")
        .kind("shelving")
        .metadata("department", "grocery");
    for width in [1200, 900] {
        for levels in [4, 3] {
            for depth in [450, 300] {
                for slotted_back in [false, true] {
                    for skirt in [true, false] {
                        let model = Shelving {
                            width,
                            levels,
                            depth,
                            skirt,
                            slotted_back,
                        }
                        .model()?;
                        shelf = shelf.variant(
                            [
                                ("width", &format!("w{width}")),
                                ("shelves", &format!("n{levels}")),
                                ("depth", &format!("d{depth}")),
                                ("back", if slotted_back { "slotted" } else { "solid" }),
                                ("skirt", if skirt { "present" } else { "absent" }),
                            ],
                            model,
                        );
                    }
                }
            }
        }
    }
    Ok(shelf
        .finish(
            "charcoal",
            "Ivory powder coat",
            Material {
                name: "Charcoal powder coat".into(),
                color: [0.205, 0.201, 0.195, 1.],
                metallic: 0.36,
                roughness: 0.38,
                ..Default::default()
            },
        )
        .finish(
            "graphite",
            "Ivory powder coat",
            Material {
                name: "Graphite steel".into(),
                color: [0.2, 0.25, 0.27, 1.],
                metallic: 0.65,
                roughness: 0.32,
                ..Default::default()
            },
        ))
}

/// Ten aisles of ten fixtures. The layout contains references only.
pub fn store(wood: &[u8]) -> Result<Catalog> {
    let mut catalog = Catalog::new(ExportProfile::YUpMeters);
    catalog.add(&fruit_stand(wood)?)?;
    catalog.add(&shelving()?)?;
    for row in 0..10 {
        for col in 0..10 {
            let name = format!("Bay_{row}_{col}");
            let at = [col as f64 * 2., 0., row as f64 * 3.];
            let p = if col % 5 == 0 {
                Placement::new(&name, "FruitStand", at)
            } else {
                let mut p = Placement::new(&name, "Gondola", at)
                    .select("shelves", if col % 2 == 0 { "n3" } else { "n4" })
                    .select("depth", if row % 3 == 0 { "d300" } else { "d450" });
                if row % 2 == 1 {
                    p = p.select("finish", "graphite");
                }
                p
            };
            catalog.place(p.yaw(if row % 2 == 0 { 0. } else { 180. }))?;
        }
    }
    Ok(catalog)
}
