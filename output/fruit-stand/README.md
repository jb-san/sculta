# Empty fruit stand

![Studio rendering of the empty oak and charcoal fruit stand](preview.png)

[Editable assembly](stand.assembly.usda) · [PBR package](stand.assembly.usdz) · [Scene Lab package](scene-lab.assembly.usdz) · [Sculta source](stand.sculta)

The [store photo concept](../imagegen/fruit-stand.png), [empty reference views](reference/empty-views.png) and [oak texture](materials/honey-oak.png) were generated for this example.

Open `stand.assembly.usda` alongside `parts/` for an editable assembly. The four groups are Frame, Cladding, Plinth and Tray. Numbered occurrences 0–3 of the cladding, backing, skirts and rails start at the front (−Y) and proceed to the right, back and left. The four corner posts start at front left. The world origin is at floor centre and +Z points up.

The dimensions are visual estimates from the reference images. The fixture measures 1,250 × 1,250 × 850 mm. The empty tray has 1,132 mm clear inside width and 31 mm of lip above the liner. To place produce, start at Z = 819 mm. The removable liner, deck and four mitred rails are separate meshes.

`stand.assembly.usdz` packs the same PBR scene into one file. `scene-lab.assembly.usdz` uses Scene Lab’s unlit wood texture convention for its viewer. Both include all component meshes and the oak texture. The studio lighting and floor in the preview are for presentation only.

## Rebuild

Build Sculta with the USD feature. From the repository root, run the following commands. The script uses the `uv_region` material option in this workspace to select different regions of the same wood image.

```bash
cargo build --locked --release -p sculta-cli --features usd
cd output/fruit-stand
../../target/release/sculta eval --strict --scene --critique \
  --out stand.assembly.usda --out stand.assembly.usdz stand.sculta
sed 's/unlit=false/unlit=true/' stand.sculta | \
  ../../target/release/sculta eval --strict --scene --out scene-lab.assembly.usdz
```

Edit dimensions at the top of `stand.sculta`. To try another layout without changing the model, copy the root USDA file next to the original and change its placement transforms or deactivate individual references. Exporting again replaces the generated root.
