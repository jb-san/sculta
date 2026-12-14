# Sculta USD asset library

Build a reusable asset once, then place it by reference in many scenes. The library and CLI live in this workspace. They use Rust 1.96+ and require no other application, Python environment or native USD installation. The existing `sculta` CLI and its export conventions are unchanged.

## Try a store

Run these commands from the Sculta checkout.

```sh
cargo build --locked -p sculta-usd
wood=output/fruit-stand/materials/honey-oak.png
target/debug/sculta-usd store "$wood" target/store
target/debug/sculta-usd stand "$wood" target/stand
target/debug/sculta-usd shelves target/shelves
cargo run --locked -p sculta-usd --example populate -- target/populated
```

Open `target/store/world.usda` in a USD viewer or move the entire folder to another machine. `world.usdz` is the self-contained runtime package. The store has 20 empty fruit stands and 80 gondolas. The [populate example](examples/populate.rs) puts six cartons on a rotated shelf.

To change one bay, edit its entry in `target/store/catalog.json`. This example uses a narrow fixture with three shallow shelves, a slotted back and no skirt.

```json
{
  "name": "Bay_0_1",
  "asset": "Gondola",
  "at": [2, 0, 0],
  "yaw": 90,
  "choices": {
    "shelves": "n3",
    "width": "w900",
    "depth": "d300",
    "back": "slotted",
    "skirt": "absent",
    "finish": "graphite"
  }
}
```

Run `target/debug/sculta-usd layout target/store/catalog.json --package` to refresh both the world layer and the package. Omit `--package` for fast layout edits that update only `world.usda`. The latter reads manifests and leaves any existing USDZ unchanged. Keep the generated dependency list intact. Rerunning `store` resets the example layout.

## Build your own asset

Supply a script and any files it reads as explicit key-to-file bindings. Evaluation includes all named parts, enables strict manifold checks and disables filesystem imports.

```sh
target/debug/sculta-usd build Display examples/grocery-fixture/fixture.sculta target/display
target/debug/sculta-usd build Stand output/fruit-stand/stand.sculta target/custom \
  materials/honey-oak.png=output/fruit-stand/materials/honey-oak.png
```

For Rust projects, add a path dependency on `crates/sculta-usd` from this checkout. The crate is also usable entirely in memory.

```rust
use sculta_usd::{Asset, Catalog, ExportProfile, Model, Placement, Result};

fn main() -> Result<()> {
    let model = Model::script(
        r#"units("mm")
deck = box(1200,500,40,z0=0) | mat("Paint",roughness=0.4) | group("Base")"#,
        &Default::default(),
    )?.top_surface("Deck", "Base/deck")?;
    let asset = Asset::new("Display")
        .kind("display_table")
        .metadata("department", "produce")
        .model(model);
    let mut store = Catalog::new(ExportProfile::YUpMeters);
    store.add(&asset)?;
    store.place(Placement::new("Table", "Display", [3., 0., 2.]).yaw(90.))?;
    let top = store.layout().anchor("Table", "Deck")?;
    let point = top.point([0.1, 0.], 0.)?;
    assert!((point[1] - 0.04).abs() < 1e-6);
    let stage = store.build()?;
    let bytes = stage.usdz()?;
    assert!(bytes.starts_with(b"PK"));
    Ok(())
}
```

- `Model::from_scene(&scene)` preserves Sculta group names and transforms. `Model::new(Unit::Millimeter).part("Frame/back", mesh)` accepts a `PolyMesh` directly. Use `place(path, Arc<PolyMesh>, Trs)` to share a prototype. Use ASCII USD identifiers for names and slash-separated groups for part paths.
- `Asset::build(profile)` returns an `Artifact` and a typed `Manifest`. `Artifact::files()` exposes relative paths and bytes. Use `write_to` for a folder, `usdz` for package bytes or `write_with_package` for both. Export into a dedicated folder. Rebuilding replaces changed files and leaves unused old files alone.
- Models are authored Z-up in the declared unit. Both profiles convert actual coordinates to metres. `YUpMeters` maps `(x,y,z)` to `(x,z,-y)`. `ZUpMeters` keeps the axes. The default origin is the centre of the bottom of the model bounds. Choose `Origin::AsAuthored` or `Origin::Point([x,y,z])` for a fixed datum across variants.
- Placements use world metres and yaw in degrees around the stage up axis. USD native instances are the default. Choose `Placement::editable()` or set `"instanceable": false` for per-placement edits to descendants. Different variant selections can produce different USD prototypes.

## Configure parts and materials

The gondola recipe in [fixtures.rs](src/fixtures.rs) exports the following USD variant sets. The first entry in each row is the default.

| Set | Choices |
| --- | --- |
| `shelves` | `n4`, `n3` |
| `width` | `w1200`, `w900` in mm |
| `depth` | `d450`, `d300` shelf depth in mm |
| `back` | `solid`, `slotted` |
| `skirt` | `present`, `absent` |
| `finish` | `original`, `charcoal`, `graphite` |
| `lod` | `full`, `proxy` |

For custom dimensions, call `fixtures::Shelving { levels: 5, ..Default::default() }.model()?`. For a new asset family, supply one `Asset::variant([("shelves", "n5")], model)` per combination of geometry choices. The first configuration supplies the defaults. The builder requires a complete grid and reserves `finish` and `lod`. The number of configurations grows with the product of the axis sizes. Identical part files are shared within an asset.

Use `Asset::finish("oak", "Paint", material)` to replace a named material slot independently of the geometry choices. Repeating a finish name with different slots changes multiple materials together. Shared UsdPreviewSurface layers and texture files are stored once per catalog. Standard Sculta colors use display sRGB. To add a texture in Rust, use `texture_from_bytes` with PNG or JPEG data, then `TextureMap::new(texture, Channel::Diffuse)` or another channel in `Material::usd_maps`. Existing UVs are preserved. Missing UVs on textured faces are projected by face axis, including when a finish introduces a texture.

## Inspect or populate an asset

A standalone asset has this layout. A catalog places each asset under `assets/<name>/` and shares `materials/` at the catalog root. To distribute just one fixture, build it with `Asset::build` or the individual CLI commands.

| File | Purpose |
| --- | --- |
| `asset.usda` | Stable default prim `/Asset`, component kind, identity, custom data and default selections |
| `variants.usda` | Native variant definitions referencing the appropriate model |
| `model*.usda` | Group hierarchy, placements, material bindings and selectable proxy boxes |
| `geometry/*.usdc` | Reusable binary part meshes with UVs and face subsets |
| `materials/*.usda`, `materials/textures/` | Shared shader graphs and image bytes |
| `anchors*.usda` | Named transforms with `sculta:role` and `sculta:size` |
| `collision*.usda` | Invisible oriented part bounds with PhysicsCollisionAPI |
| `manifest.json` | Profile, semantic tags, choices, bounds, part paths, material names and anchors |
| `preview.png`, `source/` | Default geometry preview and available scripts with attachments |

Use `Manifest::model(&choices)` to retrieve the selected geometry and anchors. On a stage, read `customData` keys `type`, `fixtureKind` and any additional metadata on the asset root. Each model gets `FloorContact`. The empty stand supplies `ProductSurface` and `PriceLabel`. Shelves supply `Deck`, `Shelf_0`, `Label_0` and additional pairs for the selected count.

`top_surface` uses the upper bounds of an axis-aligned part. Define `Anchor::surface` or `Anchor::point` explicitly for a smaller usable area, a label or a rotated face. Published orientations are XYZW quaternions. `Surface::point([across, depth], lift)` transforms a point from the surface frame into the stage and checks the point against the patch. The caller must allow for the footprint of the item being placed. Placement is computed when building the layout, so recompute dependent product positions after moving a fixture or changing shelves.

Proxy and collision boxes approximate each part, including any openings. Use `Asset::collision(false)` to omit collision data. The optional CPU preview shows shape and colors. Inspect textured shading in a USD renderer. The USDZ excludes previews, metadata sidecars and authoring sources.

## Reference existing files

`Layout::register("display/asset.usda", manifest)` registers a published asset with a matching profile. `Layout::from_catalog` reloads the generated catalog without loading meshes. For third-party files with a default prim, provide their actual conventions so the layout can convert the units and axes once.

```rust
use sculta_usd::{ExportProfile, Layout, Placement, Result, Unit};

fn main() -> Result<()> {
    let mut layout = Layout::new(ExportProfile::YUpMeters);
    layout.reference("Legacy", "legacy/stand.assembly.usda",
                     ExportProfile::ZUpMeters, Unit::Millimeter)?;
    layout.place(Placement::new("Island", "Legacy", [4., 0., 2.]))?;
    let world = layout.layer()?;
    assert!(world.contains("legacy/stand.assembly.usda"));
    Ok(())
}
```

Use `layout.write_to(directory)` to emit the world layer beside the referenced folders. External references preserve the referenced root transform and require a relative path under that directory. Raw external files have no Sculta manifest to validate variant names or resolve anchors. When importing a nested catalog asset into Sculta meshes, use `sculta_core::usd::read_usd_parts_in(path, catalog_directory, None)` to allow shared materials within the catalog. The normal single-file importer restricts dependencies to the layer's directory.

## Start from a reference image

```sh
target/debug/sculta-usd photo output/fruit-stand/reference/empty-views.png \
  1250 113,88,546,345 target/photo output/fruit-stand/materials/honey-oak.png
target/debug/sculta-usd panel assets/launch/01_steel_flange.png 250 target/sign
```

The photo recipe targets square produce stands with two to ten horizontal warm wood boards. Supply a measured width in mm and a straight-on front rectangle in pixels as `x,y,width,height`, or `full` for a pre-cropped elevation. Exclude the top and background. The recipe estimates height, plinth, seam width and board count. It uses a supplied swatch or a sampled wood color. Perspective and lighting affect the measurements. The example estimates 790 mm high, while the modeled stand is 850 mm. In Rust, edit the public fields of `reference::measure_stand(...)?` before calling `estimate.asset(wood)?`. The generated Sculta script is also editable.

For signs and product artwork, `panel` uses the image directly on the front face and preserves its aspect ratio. Both recipes accept PNG or JPEG. Arbitrary single-image 3D reconstruction is outside these recipes.

## Verify

```sh
cargo test --locked -p sculta-usd
uv run --python 3.13 --with usd-core python bench/verify_catalog.py
```

The optional Python check opens a relocated catalog and an isolated USDZ in Pixar OpenUSD. It checks all 32 gondola configurations, material bindings, textures, anchors, collision proxies, instancing and layout edits.
