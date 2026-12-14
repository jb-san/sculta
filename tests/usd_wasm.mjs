import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { loadSculta } from "../lib/index.mjs";

const path = new URL("../target/wasm32-unknown-unknown/wasm-release/sculta_wasm.wasm", import.meta.url);
const module = new WebAssembly.Module(readFileSync(path));
assert.deepEqual(WebAssembly.Module.imports(module), [], "USD build must run without host imports");
const engine = await loadSculta(module);
const source = engine.createSession();
source.eval('units("mm")\nplate = box(40,30,5)\npin = cyl(1,10,at=(30,0,0))');
for (const ext of ["usda", "usdc", "usd", "usdz"]) {
  const dest = engine.createSession();
  const file = "kit." + ext;
  dest.insertAsset(file, source.exportSceneBytes(ext));
  const result = dest.eval('units("mm")\nload_scene("' + file + '")');
  assert.deepEqual(result.parts.plate.size, [40, 30, 5]);
  assert.equal(result.parts.pin.watertight, true);
  dest.free();
}
source.free();

const kiosk = engine.createSession();
kiosk.insertAsset("sign.png", readFileSync(new URL("../assets/launch/01_steel_flange.png", import.meta.url)));
kiosk.eval('_panel = box(1,0.1,1) | mat("Sign",texture="sign.png",unlit=true,projection="front")\ninst(_panel,at=[(0,0,1),(0,0,3)],name="panel")');
assert.throws(() => kiosk.exportSceneBytes("usdc"), /usdz/);
const copy = engine.createSession();
copy.insertAsset("kit.usdz", kiosk.exportSceneBytes("assembly.usdz"));
const result = copy.eval('load_scene("kit.usdz")');
assert.deepEqual(Object.keys(result.parts).sort(), ["panel_0", "panel_1"]);
assert.throws(() => copy.exportSceneBytes("usda"), /usdz/);
assert.ok(copy.exportSceneBytes("usdz").length > 50000);
copy.free();
kiosk.free();
