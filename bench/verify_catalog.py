"""Validate the Sculta retail catalog with Pixar OpenUSD, independent of the Rust writer.

Run with uv run --python 3.13 --with usd-core python bench/verify_catalog.py
"""

import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from pxr import Usd, UsdGeom, UsdPhysics, UsdShade, UsdUtils


ROOT = Path(__file__).resolve().parents[1]
WOOD = ROOT / "output/fruit-stand/materials/honey-oak.png"


def check_stage(path):
    stage = Usd.Stage.Open(str(path))
    assert stage and stage.GetDefaultPrim() and not stage.GetCompositionErrors()
    assert UsdGeom.GetStageMetersPerUnit(stage) == 1
    assert UsdGeom.GetStageUpAxis(stage) == "Y"
    _, _, missing = UsdUtils.ComputeAllDependencies(str(path))
    assert not missing, missing
    stage.SetEditTarget(stage.GetSessionLayer())
    return stage


def close(actual, expected):
    assert len(actual) == len(expected)
    assert all(abs(a - b) < 1e-6 for a, b in zip(actual, expected)), (actual, expected)


def position(prim):
    return UsdGeom.Xformable(prim).ComputeLocalToWorldTransform(Usd.TimeCode.Default()).ExtractTranslation()


def material(prim):
    mat, _ = UsdShade.MaterialBindingAPI(prim).ComputeBoundMaterial()
    assert mat and mat.ComputeSurfaceSource()[0].GetIdAttr().Get() == "UsdPreviewSurface"
    return mat.GetPrim().GetDisplayName()


def check_store(path):
    stage = check_stage(path)
    root = stage.GetDefaultPrim()
    bays = root.GetChildren()
    assert len(bays) == 100 and all(p.IsInstance() for p in bays)
    assert len(stage.GetPrototypes()) == 9
    prims = list(Usd.PrimRange(root, Usd.TraverseInstanceProxies()))
    meshes = [p for p in prims if p.IsA(UsdGeom.Mesh)]
    assert len(meshes) == 1600
    assert len([p for p in prims if p.HasAPI(UsdPhysics.CollisionAPI)]) == len(meshes)
    assert sum(p.GetCustomDataByKey("fixtureKind") == "produce_display" for p in bays) == 20
    assert sum(p.GetCustomDataByKey("fixtureKind") == "shelving" for p in bays) == 80
    close(position(stage.GetPrimAtPath("/World/Bay_0_0/Anchors/ProductSurface")), [0, 0.819, 0])
    close(position(stage.GetPrimAtPath("/World/Bay_1_2/Anchors/Shelf_0")), [4, 0.412, 3.025])
    assert material(stage.GetPrimAtPath("/World/Bay_1_2/Geometry/Base/deck")) == "Graphite steel"
    oak = stage.GetPrimAtPath("/World/Bay_0_0/Geometry/Cladding/lower_0")
    assert material(oak) == "Honey oak"
    assert oak.GetAttribute("primvars:st").Get()
    textures = [p.GetAttribute("inputs:file").Get() for p in prims if p.HasAttribute("inputs:file")]
    assert len(textures) == 20 and all(t.resolvedPath for t in textures)
    print(f"{path.name} passed with {len(bays)} instances and {len(meshes)} meshes")


def check_shelves(path):
    manifest = json.loads(path.with_name("manifest.json").read_text())
    stage = check_stage(path)
    root = stage.GetDefaultPrim()
    assert root.GetVariantSets().GetAllVariantSelections() == manifest["defaults"]
    assert len(manifest["models"]) == 32
    for model in manifest["models"]:
        for key, value in model["choices"].items():
            assert root.GetVariantSet(key).SetVariantSelection(value)
        meshes = [p for p in stage.Traverse() if p.IsA(UsdGeom.Mesh)]
        assert {str(p.GetPath()).removeprefix("/Asset/Geometry/") for p in meshes} == set(model["parts"])
        anchors = root.GetChild("Anchors").GetChildren()
        assert {p.GetName() for p in anchors} == set(model["anchors"])
        for prim in anchors:
            anchor = model["anchors"][prim.GetName()]
            close(position(prim), anchor["center"])
            close(prim.GetAttribute("sculta:size").Get(), anchor["size"])
            assert prim.GetAttribute("sculta:role").Get() == anchor["role"]
        assert not stage.GetCompositionErrors()
    for choice, name in [("charcoal", "Charcoal powder coat"), ("graphite", "Graphite steel"),
                         ("original", "Ivory powder coat")]:
        assert root.GetVariantSet("finish").SetVariantSelection(choice)
        assert material(stage.GetPrimAtPath("/Asset/Geometry/Base/deck")) == name
    assert root.GetVariantSet("lod").SetVariantSelection("proxy")
    assert not any(p.IsA(UsdGeom.Mesh) for p in stage.Traverse())
    proxies = [p for p in Usd.PrimRange(root.GetChild("Proxy")) if p.IsA(UsdGeom.Cube)]
    assert len(proxies) == len(meshes)
    print("All geometry combinations, anchors, finishes and proxy switching passed")


def main():
    with TemporaryDirectory() as tmp:
        build = Path(tmp) / "build"
        subprocess.run(["cargo", "run", "--locked", "-p", "sculta-usd", "--", "store",
                        WOOD, build], cwd=ROOT, check=True)
        moved = build.rename(Path(tmp) / "relocated")
        check_store(moved / "world.usda")
        check_shelves(moved / "assets/Gondola/asset.usda")
        # No editable layers beside the package, even under the original path.
        package = (moved / "world.usdz").rename(Path(tmp) / "standalone.usdz")
        check_store(package)
        index = moved / "catalog.json"
        edited = json.loads(index.read_text())
        edited["placements"][1]["choices"].update({"shelves": "n3", "skirt": "absent"})
        index.write_text(json.dumps(edited))
        subprocess.run(["cargo", "run", "--locked", "-p", "sculta-usd", "--", "layout",
                        index, "--package"], cwd=ROOT, check=True)
        for suffix in ["usda", "usdz"]:
            stage = check_stage(moved / f"world.{suffix}")
            bay = stage.GetPrimAtPath("/World/Bay_0_1")
            assert bay.GetVariantSet("shelves").GetVariantSelection() == "n3"
            assert not stage.GetPrimAtPath("/World/Bay_0_1/Geometry/Base/skirt")
            assert not stage.GetPrimAtPath("/World/Bay_0_1/Anchors/Shelf_3")
        print("Repackaged layout edits passed")


if __name__ == "__main__":
    main()
