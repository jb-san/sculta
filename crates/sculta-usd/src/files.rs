use crate::text::relative;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write},
    path::Path,
    sync::Arc,
};

/// Complete, relocatable folder. The stage can also be packaged without disk I/O.
#[derive(Clone, Debug)]
pub struct Artifact {
    pub(crate) root: String,
    pub(crate) files: BTreeMap<String, Arc<[u8]>>,
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))[..24].to_owned()
}

impl Artifact {
    pub(crate) fn new(root: &str) -> Self {
        Self {
            root: root.into(),
            files: BTreeMap::new(),
        }
    }
    pub fn entry(&self) -> &str {
        &self.root
    }
    pub fn files(&self) -> &BTreeMap<String, Arc<[u8]>> {
        &self.files
    }
    pub(crate) fn put(&mut self, path: &str, data: impl Into<Arc<[u8]>>) -> Result<()> {
        relative(path)?;
        let bytes = data.into();
        if let Some(old) = self.files.get(path) {
            ensure!(old == &bytes, "conflicting output {path}");
        } else {
            self.files.insert(path.into(), bytes);
        }
        Ok(())
    }
    pub(crate) fn text(&mut self, path: &str, text: String) -> Result<()> {
        self.put(path, text.into_bytes())
    }
    pub(crate) fn json(&mut self, path: &str, data: &impl serde::Serialize) -> Result<()> {
        self.put(path, serde_json::to_vec_pretty(data)?)
    }
    pub(crate) fn runtime_files(&self) -> impl Iterator<Item = (&String, &Arc<[u8]>)> {
        self.files.iter().filter(|(path, _)| {
            *path != &self.root
                && !path.ends_with(".json")
                && !path.ends_with(".sculta")
                && !path.ends_with("preview.png")
                && !path.starts_with("source/")
                && !path.contains("/source/")
        })
    }

    /// USDZ contains runtime data only. Keep the folder for source, manifest and previews.
    pub fn usdz(&self) -> Result<Vec<u8>> {
        let mut archive = openusd::usdz::ArchiveWriter::new(Cursor::new(Vec::new()));
        archive.add_layer(
            &self.root,
            self.files.get(&self.root).context("missing root")?,
        )?;
        for (path, data) in self.runtime_files() {
            archive.add_layer(path, data)?;
        }
        Ok(archive.finish()?.into_inner())
    }
    /// Write the editable folder and a sibling runtime package in that folder.
    pub fn write_with_package(&self, dir: impl AsRef<Path>) -> Result<()> {
        let filename = format!("{}.usdz", self.root.trim_end_matches(".usda"));
        let mut package = Self::new(&filename);
        package.put(&filename, self.usdz()?)?;
        self.write_to(&dir)?;
        package.write_to(dir)
    }

    /// Write dependencies first. Replace each changed file by rename, never
    /// writing through a symlink or truncating an existing content-addressed file.
    pub fn write_to(&self, dir: impl AsRef<Path>) -> Result<()> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        for (name, bytes) in self
            .files
            .iter()
            .filter(|(k, _)| **k != self.root)
            .chain(self.files.get_key_value(&self.root))
        {
            let mut path = dir.to_path_buf();
            for component in name.split('/') {
                path.push(component);
                ensure!(!path.is_symlink(), "refusing symlink {}", path.display());
            }
            fs::create_dir_all(path.parent().context("missing parent")?)?;
            if path.is_file()
                && path.metadata()?.len() == bytes.len() as u64
                && fs::read(&path)? == **bytes
            {
                continue;
            }
            let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
            let mut file = fs::File::create_new(&tmp)
                .with_context(|| format!("creating {}", tmp.display()))?;
            let result = file.write_all(bytes).and_then(|_| {
                drop(file);
                fs::rename(&tmp, &path)
            });
            if result.is_err() {
                let _ = fs::remove_file(tmp);
            }
            result.with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(())
    }
}
