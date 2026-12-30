use std::{
    fs::{self, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use uuid::Uuid;

use crate::{
    errors::{Error, Result},
    storage::safely_located,
};

use super::{Artifact, Manifest, RuntimeCache, acl::RuntimeAcl, cache::publish_without_replace};

const RECEIPT: &str = ".wepelocal-verified-v2";

pub struct RuntimeStore {
    root: PathBuf,
}
struct OwnedStage(PathBuf);
impl Drop for OwnedStage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl RuntimeStore {
    pub fn new(root: PathBuf) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::Invalid("runtime root must be absolute"));
        }
        safely_located(&root)?;
        Ok(Self { root })
    }

    pub fn verify_tree(path: &Path) -> Result<()> {
        RuntimeAcl::new()?.tree(path)
    }

    pub fn verify_location(path: &Path) -> Result<()> {
        RuntimeAcl::new()?.location(path)
    }

    pub fn prepare(&self, id: &str, local_source: Option<&Path>) -> Result<PathBuf> {
        let acl = RuntimeAcl::new()?;
        acl.location(&self.root)?;
        let manifest = Manifest::builtin()?;
        let spec = manifest.find(id)?;
        let destination = self.path(spec);
        safely_located(&destination)?;
        if destination.try_exists()? {
            return self.installed(id);
        }
        let cached;
        let source = match local_source {
            Some(path) => path,
            None => {
                cached = RuntimeCache::new(&self.root)?.fetch(id)?;
                &cached
            }
        };
        let mut parent = self.root.join("runtime");
        create_directory(&parent)?;
        acl.location(&parent)?;
        parent.push(&spec.id);
        create_directory(&parent)?;
        acl.location(&parent)?;
        let staging = parent.join(format!(".install-{}", Uuid::new_v4()));
        fs::create_dir(&staging)?;
        let scratch = OwnedStage(staging);
        if let Some(archive_root) = &spec.archive_root {
            let extracted = spec.stage_zip(source, &scratch.0)?;
            let archive = extracted.root().join(archive_root);
            install_crt(&archive, &spec.id)?;
            write_receipt(&archive, spec)?;
            acl.tree(&archive)?;
            publish_without_replace(&archive, &destination)?;
        } else {
            safely_located(source)?;
            let mut input = OpenOptions::new().read(true).share_mode(1).open(source)?;
            if !input.metadata()?.is_file() {
                return Err(Error::DownloadIntegrity);
            }
            spec.verify_reader(&mut input)?;
            input.seek(SeekFrom::Start(0))?;
            let payload = scratch.0.join("payload");
            fs::create_dir(&payload)?;
            let mut output = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(payload.join(&spec.entrypoints[0]))?;
            io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            drop(output);
            write_receipt(&payload, spec)?;
            acl.tree(&payload)?;
            publish_without_replace(&payload, &destination)?;
        }
        self.installed(id)
    }

    pub fn installed(&self, id: &str) -> Result<PathBuf> {
        let acl = RuntimeAcl::new()?;
        acl.location(&self.root)?;
        let manifest = Manifest::builtin()?;
        let spec = manifest.find(id)?;
        let path = self.path(spec);
        let receipt = path.join(RECEIPT);
        safely_located(&receipt)?;
        match fs::metadata(&receipt) {
            Ok(info) if info.is_file() && info.len() == 64 => {}
            Ok(_) => return Err(Error::DownloadIntegrity),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return if path.try_exists()? {
                    Err(Error::DownloadIntegrity)
                } else {
                    Err(Error::RuntimeMissing)
                };
            }
            Err(err) => return Err(err.into()),
        }
        acl.tree(&path)?;
        if fs::read_to_string(&receipt)? != spec.sha256 {
            return Err(Error::DownloadIntegrity);
        }
        for entrypoint in &spec.entrypoints {
            let entry = path.join(entrypoint);
            safely_located(&entry)?;
            if !entry.is_file() {
                return Err(Error::RuntimeMissing);
            }
            if spec.archive_root.is_none() {
                spec.verify_file(&entry)?;
            }
        }
        Ok(path)
    }

    fn path(&self, spec: &Artifact) -> PathBuf {
        self.root
            .join("runtime")
            .join(&spec.id)
            .join(String::from(spec.version.clone()))
    }
}

fn install_crt(archive: &Path, id: &str) -> Result<()> {
    use sha2::{Digest, Sha256};

    let Some(pins) = option_env!("WEPELOCAL_CRT_PINS") else {
        return Ok(());
    };
    let destination = match id {
        "apache" => archive.join("bin"),
        "php" => archive.to_owned(),
        _ => return Ok(()),
    };
    let exe = std::env::current_exe()?;
    let source = exe
        .parent()
        .ok_or(Error::RuntimeMissing)?
        .join("resources/crt");
    for pin in pins.split(';') {
        let (name, hash) = pin.split_once(':').ok_or(Error::DownloadIntegrity)?;
        if !name.ends_with(".dll")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
        {
            return Err(Error::DownloadIntegrity);
        }
        let path = source.join(name);
        safely_located(&path)?;
        let mut input = OpenOptions::new().read(true).share_mode(1).open(path)?;
        if !input.metadata()?.is_file() || input.metadata()?.len() > 8 * 1024 * 1024 {
            return Err(Error::DownloadIntegrity);
        }
        let mut digest = Sha256::new();
        io::copy(&mut input, &mut digest)?;
        if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(hash) {
            return Err(Error::DownloadIntegrity);
        }
        input.rewind()?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(destination.join(name))?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()?;
    }
    Ok(())
}

fn create_directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn write_receipt(dir: &Path, spec: &Artifact) -> Result<()> {
    let mut receipt = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join(RECEIPT))?;
    receipt.write_all(spec.sha256.as_bytes())?;
    receipt.sync_all()?;
    Ok(())
}
