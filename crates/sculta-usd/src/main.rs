use anyhow::{bail, ensure, Context, Result};
use sculta_usd::{fixtures, reference, Asset, ExportProfile, Layout, Model};
use std::{collections::BTreeMap, env, fs, path::Path};

const USAGE: &str = "sculta-usd commands
  build NAME SCRIPT DIR [KEY=FILE ...]
  stand WOOD DIR
  shelves DIR
  store WOOD DIR
  layout CATALOG_JSON [--package]
  photo IMAGE WIDTH_MM X,Y,W,H|full DIR [WOOD]
  panel IMAGE WIDTH_MM DIR

Build commands emit an editable folder and a USDZ.
Layout regenerates world.usda alongside the supplied JSON index. Add --package to refresh world.usdz.";

fn region(value: &str) -> Result<Option<[u32; 4]>> {
    if value == "full" {
        return Ok(None);
    }
    let coords = value
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()?;
    Ok(Some(
        coords
            .try_into()
            .ok()
            .context("expected x,y,width,height")?,
    ))
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let profile = ExportProfile::YUpMeters;
    let (artifact, dir) = match args.as_slice() {
        [cmd] if cmd == "--help" || cmd == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [cmd, index, option] if cmd == "layout" && option == "--package" => {
            Layout::repackage(index)?;
            println!(
                "{}",
                Path::new(index).with_file_name("world.usdz").display()
            );
            return Ok(());
        }
        [cmd, index] if cmd == "layout" => {
            let path = Path::new(index).canonicalize()?;
            let dir = path.parent().context("missing catalog directory")?;
            Layout::from_catalog(&path)?.write_to(dir)?;
            println!("{}", dir.join("world.usda").display());
            return Ok(());
        }
        [cmd, img, width, dir] if cmd == "panel" => {
            let sign = reference::panel(&fs::read(img)?, width.parse()?)?;
            (sign.build(profile)?.0, dir)
        }
        [cmd, img, width, crop, dir, wood @ ..] if cmd == "photo" && wood.len() <= 1 => {
            let estimate =
                reference::measure_stand(&fs::read(img)?, width.parse()?, region(crop)?)?;
            println!("{}", serde_json::to_string_pretty(&estimate)?);
            let wood = wood.first().map(fs::read).transpose()?;
            let stand = estimate.asset(wood.as_deref())?;
            (stand.build(profile)?.0, dir)
        }
        [cmd, wood, dir] if cmd == "store" => (fixtures::store(&fs::read(wood)?)?.build()?, dir),
        [cmd, wood, dir] if cmd == "stand" => (
            fixtures::fruit_stand(&fs::read(wood)?)?.build(profile)?.0,
            dir,
        ),
        [cmd, dir] if cmd == "shelves" => (fixtures::shelving()?.build(profile)?.0, dir),
        [cmd, name, script, dir, inputs @ ..] if cmd == "build" => {
            let mut files = BTreeMap::new();
            for entry in inputs {
                let (key, path) = entry
                    .split_once('=')
                    .context("use key=filename for each attachment")?;
                ensure!(
                    files
                        .insert(key.to_owned(), fs::read(path)?.into())
                        .is_none(),
                    "duplicate input {key}"
                );
            }
            let model = Model::script(&fs::read_to_string(script)?, &files)?;
            (Asset::new(name).model(model).build(profile)?.0, dir)
        }
        _ => bail!("{USAGE}"),
    };
    artifact.write_with_package(dir)?;
    println!("{}", Path::new(dir).join(artifact.entry()).display());
    Ok(())
}
