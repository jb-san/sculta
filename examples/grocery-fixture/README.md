# A modular grocery fixture

Build an empty 1,200 mm wide, 2,000 mm high gondola. The aisle faces −Y. This is a visual fixture for layout work. The dimensions are examples, and the model omits fasteners and load-bearing brackets.

Run these commands from the repository root with Rust 1.96 or newer.

```bash
cargo build --locked --release -p sculta-cli --features usd
src=examples/grocery-fixture
out=target/fixtures/gondola
target/release/sculta eval --strict --scene \
  --out "$out/fixture.assembly.usda" --out "$out/fixture.assembly.usdz" \
  --view iso --render "$out/fixture.png" "$src/fixture.sculta"
target/release/sculta eval --strict --out "$out/shallow.usdc" "$src/shallow.sculta"
cp "$src/three-shelf.usda" "$out/"
target/release/sculta inspect --unit mm "$out/three-shelf.usda"
```

Open `fixture.assembly.usda` in Scene Lab or another USD viewer. Move the entire folder together. The equivalent `fixture.assembly.usdz` contains the base layout and all of its dependencies for sharing.

| Group | Separate components | Placements |
| --- | --- | --- |
| Frame | Back panel, slotted upright | One back, two uprights |
| Base | Deck, skirt, foot | One deck, one skirt, two feet |
| Shelves | Folded shelf | Four shelves |

Each component in `parts/` is a standalone USDC layer. The root layer references those files and sets the placement of each occurrence. One shelf definition serves all four placements. The file names include a content hash so different versions can coexist. Keep old files while other layouts reference them.

## Make another layout

- Change `levels`, `pitch` or `folded(450)` in [fixture.sculta](fixture.sculta) and export under a different root name. Keep the highest shelf within the frame. The script uses a rear-edge origin so depth changes extend toward the aisle.
- To keep following edits to the base, copy [three-shelf.usda](three-shelf.usda) alongside the root. This small layer references the base, deactivates `shelf_1`, moves `shelf_2` to 1,015 mm, and replaces only `shelf_3` with the 300 mm deep shelf from [shallow.sculta](shallow.sculta). The other parts stay linked to the base. Keep this layer and the replacement file with the folder.
- To add a shelf in a layout, copy a shelf definition from the root into the layout's `Shelves` group under a fresh name and change its translation. To change only the skirt, override `/World/Base/skirt` using the same reference technique as the top shelf. Match the original component's units and local origin.
- To edit the geometry in Sculta, use `units("mm")` followed by `load_scene("target/fixtures/gondola/fixture.assembly.usda")`. Each visible mesh becomes an editable world-space part. Export under a new name. This rebuilds an assembly from the result and leaves the original references and overrides in the source files.

## Apply a reference image

For a photo of a real fixture, use a known measurement to set the scale, then adjust the script's dimensions and shelf count. A front-facing print can use the image directly. Append this part to the script and put a PNG at `header.png` in the working directory.

```text
header = box(1000,6,240,at=(0,247,1820))
  | mat("Header",texture="header.png",projection="front",unlit=true,filter="linear")
  | group("Frame")
```

The assembly copies the image into `parts/textures/` and writes the shader graph into the header component. Check the texture in a USD viewer. The CPU preview shows geometry and material colors. See [USD interchange](../../docs/reference/language-and-formats.md#usd-interchange) for PBR maps and package options.
