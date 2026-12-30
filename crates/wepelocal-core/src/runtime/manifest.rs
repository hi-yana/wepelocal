use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read},
    path::Path,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    errors::{Error, Result},
    model::RuntimeVersion,
};

const BUILTIN: &str = include_str!("../../../../manifests/runtime-manifest.json");
const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct Manifest {
    schema_version: u64,
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub version: RuntimeVersion,
    pub arch: String,
    pub url: String,
    pub size: u64,
    pub(super) sha256: String,
    pub provenance: String,
    pub license_id: String,
    pub archive_root: Option<String>,
    pub entrypoints: Vec<String>,
    pub locale: Option<String>,
}

impl Manifest {
    pub fn builtin() -> Result<Self> {
        let manifest: Self = serde_json::from_str(BUILTIN)?;
        if manifest.schema_version != 1 {
            return Err(Error::Schema(manifest.schema_version));
        }
        let mut ids = HashSet::new();
        for artifact in &manifest.artifacts {
            crate::model::validate_slug(&artifact.id)?;
            if !ids.insert(&artifact.id)
                || artifact.size == 0
                || artifact.size > MAX_ARTIFACT_BYTES
                || artifact.sha256.len() != 64
                || !artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                || !artifact.url.starts_with("https://")
                || !artifact.provenance.starts_with("https://")
                || artifact.entrypoints.is_empty()
                || artifact.entrypoints.iter().any(|p| !safe_rel(p))
                || artifact
                    .archive_root
                    .as_deref()
                    .is_some_and(|p| p != "." && !safe_rel(p))
            {
                return Err(Error::Invalid("invalid runtime manifest artifact"));
            }
        }
        Ok(manifest)
    }

    pub fn find(&self, id: &str) -> Result<&Artifact> {
        self.artifacts
            .iter()
            .find(|a| a.id == id)
            .ok_or(Error::RuntimeMissing)
    }
}

impl Artifact {
    pub fn verify_file(&self, path: &Path) -> Result<()> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() != self.size {
            return Err(Error::DownloadIntegrity);
        }
        self.verify_reader(file)
    }

    pub(super) fn verify_reader(&self, reader: impl Read) -> Result<()> {
        let mut sha256 = Sha256::new();
        let consumed = io::copy(&mut reader.take(self.size + 1), &mut sha256)?;
        if consumed != self.size
            || !format!("{:x}", sha256.finalize()).eq_ignore_ascii_case(&self.sha256)
        {
            return Err(Error::DownloadIntegrity);
        }
        Ok(())
    }
}

fn safe_rel(input: &str) -> bool {
    input.split('/').all(|p| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && !p.ends_with(['.', ' '])
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_manifest_sets_apache_and_ts() {
        let m = Manifest::builtin().unwrap();
        assert_eq!(m.find("apache").unwrap().entrypoints, ["bin/httpd.exe"]);
        assert!(
            m.find("php")
                .unwrap()
                .entrypoints
                .iter()
                .any(|v| v == "php8apache2_4.dll")
        );
        assert!(m.find("nginx").is_err());
    }

    #[test]
    fn integrity_checks_digest_and_exact_length() {
        let mut artifact = Manifest::builtin().unwrap().artifacts.remove(0);
        artifact.size = 3;
        artifact.sha256 =
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned();
        artifact.verify_reader(&b"abc"[..]).unwrap();
        for bytes in [&b"abd"[..], &b"ab"[..], &b"abcd"[..]] {
            assert!(matches!(
                artifact.verify_reader(bytes),
                Err(Error::DownloadIntegrity)
            ));
        }
    }
}
