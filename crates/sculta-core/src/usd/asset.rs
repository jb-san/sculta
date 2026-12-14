use super::Result;
use openusd::usdz;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write},
    path::Path,
    sync::Arc,
};

/// A root layer and all its relative dependencies. A package has no sidecars.
#[derive(Default)]
pub struct UsdAsset {
    pub(super) layer: Vec<u8>,
    pub(super) files: BTreeMap<String, Arc<[u8]>>,
}

impl UsdAsset {
    pub fn layer(&self) -> &[u8] {
        &self.layer
    }
    pub fn files(&self) -> &BTreeMap<String, Arc<[u8]>> {
        &self.files
    }

    pub fn into_bytes(self) -> std::result::Result<Vec<u8>, String> {
        if self.files.is_empty() {
            Ok(self.layer)
        } else {
            Err("USD has external dependencies. Use .usdz for byte export or write the entire UsdAsset to disk".into())
        }
    }

    pub(super) fn package(mut self) -> Result<Self> {
        let mut archive = usdz::ArchiveWriter::new(Cursor::new(Vec::new()));
        archive.add_layer("scene.usdc", &self.layer)?;
        for (name, data) in &self.files {
            archive.add_layer(name, data)?;
        }
        self.layer = archive.finish()?.into_inner();
        self.files.clear();
        Ok(self)
    }

    pub(super) fn add_file(&mut self, stem: &str, ext: &str, data: Arc<[u8]>) -> Result<String> {
        let digest = Sha256::digest(&data);
        let path = format!("{stem}{:.16}.{ext}", format!("{digest:x}"));
        let entry = self
            .files
            .entry(path.clone())
            .or_insert_with(|| Arc::clone(&data));
        if entry != &data {
            return Err("USD dependency name collision".into());
        }
        Ok(path)
    }

    /// Write generated, content-addressed dependencies before publishing the root.
    /// Older assemblies in the same directory may still reference previous versions.
    pub fn write_to(&self, path: &Path) -> std::result::Result<usize, String> {
        self.write_files(path)
            .map_err(|e| format!("write {}: {e}", path.display()))
    }

    fn write_files(&self, path: &Path) -> Result<usize> {
        let parent = path.parent().ok_or("missing output directory")?;
        fs::create_dir_all(parent)?;
        if path.is_symlink() {
            return Err("refusing to overwrite a USD symlink".into());
        }
        let mut size = self.layer.len();
        for (name, bytes) in &self.files {
            let mut file = parent.to_owned();
            let mut segments = name.split('/').peekable();
            while let Some(segment) = segments.next() {
                file.push(segment);
                if file.is_symlink() {
                    return Err(format!("refusing symlink at {}", file.display()).into());
                }
                if segments.peek().is_some() && !file.is_dir() {
                    fs::create_dir(&file)?;
                }
            }
            match fs::File::create_new(&file) {
                Ok(mut f) => f.write_all(bytes)?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !file.is_file()
                        || file.metadata()?.len() != bytes.len() as u64
                        || fs::read(&file)? != **bytes
                    {
                        return Err(format!("conflicting USD dependency {}", file.display()).into());
                    }
                }
                Err(e) => return Err(e.into()),
            }
            size += bytes.len();
        }
        fs::write(path, &self.layer)?;
        Ok(size)
    }
}
