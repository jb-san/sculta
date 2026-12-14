"""Check static USD interoperability against Pixar's independent OpenUSD implementation.

cargo build --locked --release -p sculta-cli --features usd
uv run --with usd-core python bench/verify_usd.py
"""

from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from pxr import Usd, UsdGeom, UsdShade, UsdUtils

SCULTA = Path(__file__).resolve().parents[1] / "target/release/sculta"


def verify(directory: Path) -> None:
    # Produce a binary crate outside Sculta with an inherited, Y-up transform.
    scene = Usd.Stage.CreateNew(str(directory / "source.usdc"))
    UsdGeom.SetStageMetersPerUnit(scene, 0.01)
    UsdGeom.SetStageUpAxis(scene, UsdGeom.Tokens.y)
    frame = UsdGeom.Xform.Define(scene, "/Bench")
    frame.AddTranslateOp().Set((1, 2, 3))
    UsdGeom.Cube.Define(scene, "/Bench/Block").CreateSizeAttr(2)
    scene.GetRootLayer().Save()

    script = """units("mm")
load_scene("source.usdc")
plate = box(40, 30, 5) | mat("Brass", color=(0.8, 0.6, 0.2), metallic=0.9) | unwrap()
"""
    for ext in ("usda", "usd", "usdc", "usdz"):
        out = directory / f"result.{ext}"
        subprocess.run(
            [SCULTA, "eval", "--strict", "--scene", "--out", out.name],
            cwd=directory, input=script, text=True, check=True, stdout=subprocess.DEVNULL,
        )
        stage = Usd.Stage.Open(str(out))
        assert stage.GetDefaultPrim().GetPath() == "/World"
        assert UsdGeom.GetStageMetersPerUnit(stage) == 0.001
        assert UsdGeom.GetStageUpAxis(stage) == UsdGeom.Tokens.z
        block = UsdGeom.Mesh.Get(stage, "/World/Bench/Block")
        assert list(map(tuple, block.GetExtentAttr().Get())) == [(0, -40, 10), (20, -20, 30)]
        plate = UsdGeom.Mesh.Get(stage, "/World/plate")
        assert list(plate.GetFaceVertexCountsAttr().Get()) == [4] * 6
        assert plate.GetSubdivisionSchemeAttr().Get() == "none"
        st = UsdGeom.PrimvarsAPI(plate).GetPrimvar("st")
        assert st.GetInterpolation() == "faceVarying" and len(st.Get()) == 24
        material, _ = UsdShade.MaterialBindingAPI(plate).ComputeBoundMaterial()
        shader, _, _ = material.ComputeSurfaceSource()
        assert shader.GetIdAttr().Get() == "UsdPreviewSurface"
        assert abs(shader.GetInput("metallic").Get() - 0.9) < 1e-6
        print(f"OpenUSD verified {out.name}")


def verify_assembly(directory: Path) -> None:
    repo = SCULTA.parents[2]
    fixture = repo / "examples/grocery-fixture"
    src = directory / "original"
    dest = directory / "relocated"
    src.mkdir()
    shutil.copy(fixture / "three-shelf.usda", src)
    shutil.copy(repo / "assets/launch/01_steel_flange.png", directory / "art.png")
    script = (fixture / "fixture.sculta").read_text()
    script += '\nsign = box(600,10,120,at=(0,245,1870)) | mat("Sign",texture="art.png",unlit=true,projection="front",filter="nearest")\n'
    cmd = [SCULTA, "eval", "--strict", "--scene"]
    names = ["fixture.assembly.usda", "fixture.assembly.usdc", "fixture.assembly.usdz", "flat.usdz"]
    for name in names:
        cmd.extend(["--out", src / name])
    subprocess.run(cmd, input=script, cwd=directory, text=True, check=True, stdout=subprocess.DEVNULL)
    subprocess.run(
        [SCULTA, "eval", "--strict", "--out", src / "shallow.usdc", fixture / "shallow.sculta"],
        cwd=directory, check=True, stdout=subprocess.DEVNULL,
    )
    src.rename(dest)
    (directory / "art.png").unlink()
    assert len(list((dest / "parts").glob("shelf-*.usdc"))) == 1
    for name in names + ["three-shelf.usda"]:
        path = str(dest / name)
        stage = Usd.Stage.Open(path)
        assert not stage.GetCompositionErrors()
        _, _, missing = UsdUtils.ComputeAllDependencies(path)
        assert not missing, missing
        meshes = [prim for prim in stage.Traverse() if prim.IsA(UsdGeom.Mesh)]
        variant = name == "three-shelf.usda"
        assert len(meshes) == (11 if variant else 12)
        top = stage.GetPrimAtPath("/World/Shelves/shelf_3")
        if name != "flat.usdz":
            assert top.HasAuthoredReferences()
            assert top.GetAttribute("extent").Get()[0][1] == (-300 if variant else -450)
            assert top.GetAttribute("xformOp:translate").Get()[2] == 1540
        sign = stage.GetPrimAtPath("/World/sign")
        material, _ = UsdShade.MaterialBindingAPI(sign).ComputeBoundMaterial()
        shader, _, _ = material.ComputeSurfaceSource()
        assert tuple(shader.GetInput("diffuseColor").Get()) == (0, 0, 0)
        source, channel, _ = shader.GetInput("emissiveColor").GetConnectedSource()
        texture = UsdShade.Shader(source.GetPrim())
        assert channel == "rgb" and texture.GetIdAttr().Get() == "UsdUVTexture"
        assert texture.GetInput("file").Get().resolvedPath
        assert texture.GetPrim().GetAttribute("scenelab:filter").Get() == "nearest"
        reader, _, _ = texture.GetInput("st").GetConnectedSource()
        assert reader.GetInput("varname").Get() == "st"
        print(f"OpenUSD verified {name} with textures after relocation")


if __name__ == "__main__":
    with TemporaryDirectory() as work:
        verify(Path(work))
        verify_assembly(Path(work))
