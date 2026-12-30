use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use uuid::Uuid;
use zip::ZipArchive;

use crate::{
    errors::{Error, Result},
    storage::safely_located,
};

use super::Artifact;

const MAX_ENTRIES: usize = 16_384;
const MAX_EXPANDED: u64 = 768 * 1024 * 1024;
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_RATIO: u64 = 2_000;

/// Temporary extraction owned by this operation. Paths remain unpublished.
pub struct StagedZip {
    path: PathBuf,
}

impl StagedZip {
    pub fn root(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagedZip {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl Artifact {
    pub fn stage_zip(&self, input: &Path, parent: &Path) -> Result<StagedZip> {
        let archive_root = self
            .archive_root
            .as_deref()
            .ok_or(Error::Invalid("artifact is not a ZIP"))?;
        if !parent.is_absolute() {
            return Err(Error::Invalid("staging directory must be absolute"));
        }
        safely_located(parent)?;
        safely_located(input)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1);
        }
        let mut file = options.open(input)?;
        if !file.metadata()?.is_file() {
            return Err(Error::DownloadIntegrity);
        }
        self.verify_reader(&mut file)?;
        file.seek(SeekFrom::Start(0))?;
        let mut zip = ZipArchive::new(file).map_err(|_| Error::Invalid("invalid ZIP directory"))?;
        if zip.is_empty() || zip.len() > MAX_ENTRIES {
            return Err(Error::Invalid("ZIP entry count out of range"));
        }

        let mut total = 0_u64;
        let mut explicit = HashSet::new();
        let mut names = HashMap::<String, (String, bool)>::new();
        for i in 0..zip.len() {
            let entry = zip
                .by_index(i)
                .map_err(|_| Error::Invalid("unsupported ZIP entry"))?;
            let name = entry
                .name()
                .map_err(|_| Error::Invalid("invalid ZIP filename encoding"))?;
            let dir = entry.is_dir();
            let name = name.strip_suffix('/').unwrap_or(&name);
            if !validate_archive_path(name)
                || entry.is_symlink()
                || (!dir && !entry.is_file())
                || entry.encrypted()
            {
                return Err(Error::Invalid("unsafe or unsupported ZIP entry"));
            }
            if archive_root != "." && name.split('/').next() != Some(archive_root) && !dir {
                // Packages can include separate top-level license/readme files, never entrypoints.
                if name.contains('/') || entry.size() > 1024 * 1024 {
                    return Err(Error::Invalid("unexpected ZIP root"));
                }
            }
            if dir && entry.size() != 0 {
                return Err(Error::Invalid("ZIP directory contains file data"));
            }
            if entry.size() > MAX_ENTRY
                || entry.size() > entry.compressed_size().saturating_mul(MAX_RATIO)
            {
                return Err(Error::Invalid("ZIP entry exceeds expansion limit"));
            }
            total = total
                .checked_add(entry.size())
                .filter(|&n| n <= MAX_EXPANDED)
                .ok_or(Error::Invalid("ZIP exceeds expansion limit"))?;
            if !explicit.insert(name.to_ascii_lowercase()) {
                return Err(Error::Invalid("duplicate ZIP entry"));
            }
            let mut prefix = name;
            let mut is_directory = dir;
            loop {
                match names.entry(prefix.to_ascii_lowercase()) {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert((prefix.to_owned(), is_directory));
                    }
                    std::collections::hash_map::Entry::Occupied(e)
                        if e.get().0 == prefix && e.get().1 == is_directory => {}
                    _ => return Err(Error::Invalid("conflicting Windows ZIP paths")),
                }
                let Some((next, _)) = prefix.rsplit_once('/') else {
                    break;
                };
                prefix = next;
                is_directory = true;
            }
        }
        for path in &self.entrypoints {
            let name = if archive_root == "." {
                path.clone()
            } else {
                format!("{archive_root}/{path}")
            };
            if !names
                .get(&name.to_ascii_lowercase())
                .is_some_and(|(actual, is_dir)| actual == &name && !is_dir)
            {
                return Err(Error::Invalid("missing runtime entrypoint"));
            }
        }

        let path = parent.join(format!(".wepelocal-stage-{}", Uuid::new_v4()));
        fs::create_dir(&path)?;
        let staged = StagedZip { path };
        for i in 0..zip.len() {
            let entry = zip
                .by_index(i)
                .map_err(|_| Error::Invalid("unsupported ZIP entry"))?;
            let name = entry
                .name()
                .map_err(|_| Error::Invalid("invalid ZIP filename encoding"))?;
            let out = staged.path.join(name.trim_end_matches('/'));
            if entry.is_dir() {
                fs::create_dir_all(out)?;
            } else {
                let parent = out
                    .parent()
                    .ok_or(Error::Invalid("missing ZIP file parent"))?;
                fs::create_dir_all(parent)?;
                let mut output = OpenOptions::new().write(true).create_new(true).open(out)?;
                let expected = entry.size();
                let count = io::copy(&mut entry.take(expected + 1), &mut output)?;
                if count != expected {
                    return Err(Error::Invalid("ZIP entry length mismatch"));
                }
            }
        }
        Ok(staged)
    }
}

fn validate_archive_path(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 512
        && name.split('/').all(|part| {
            if part.is_empty()
                || part.len() > 240
                || part == "."
                || part == ".."
                || part.ends_with(['.', ' '])
                || !part.bytes().all(|b| {
                    (32..127).contains(&b)
                        && !matches!(b, b'\\' | b':' | b'<' | b'>' | b'"' | b'|' | b'?' | b'*')
                })
            {
                return false;
            }
            let base = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_lowercase();
            !matches!(base.as_str(), "con" | "prn" | "aux" | "nul")
                && !["com", "lpt"].iter().any(|p| {
                    base.strip_prefix(p).is_some_and(|suffix| {
                        suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit()
                    })
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn unsafe_archives_are_refused_before_staging() {
        let fixture =
            Fixture(std::env::temp_dir().join(format!("wepelocal-zip-test-{}", Uuid::new_v4())));
        fs::create_dir(&fixture.0).unwrap();
        let input = fixture.0.join("input.zip");
        let parent = fixture.0.join("stage");
        fs::create_dir(&parent).unwrap();
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, expected) in [
            ("pkg/../input.txt", "unsafe or unsupported ZIP entry"),
            ("pkg/file.txt:stream", "unsafe or unsupported ZIP entry"),
            ("pkg/NUL.txt", "unsafe or unsupported ZIP entry"),
            ("pkg/MAIN.EXE", "duplicate ZIP entry"),
            ("symlink", "unsafe or unsupported ZIP entry"),
        ] {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("pkg/main.exe", stored).unwrap();
            zip.write_all(b"fixture").unwrap();
            if name == "symlink" {
                zip.add_symlink("pkg/link", "main.exe", stored).unwrap();
            } else {
                zip.start_file(name, stored).unwrap();
                zip.write_all(b"fixture").unwrap();
            }
            let bytes = zip.finish().unwrap().into_inner();
            fs::write(&input, &bytes).unwrap();
            let mut artifact: Artifact = serde_json::from_value(serde_json::json!({
                "id": "test", "version": "1.0", "arch": "any", "url": "https://example.invalid/test.zip",
                "size": bytes.len(), "sha256": format!("{:x}", Sha256::digest(&bytes)),
                "provenance": "fixture", "license_id": "test", "archive_root": "pkg", "entrypoints": ["main.exe"]
            })).unwrap();
            assert!(
                matches!(artifact.stage_zip(&input, &parent), Err(Error::Invalid(reason)) if reason == expected),
                "{name}"
            );
            assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
            artifact.size += 1;
            assert!(matches!(
                artifact.stage_zip(&input, &parent),
                Err(Error::DownloadIntegrity)
            ));
        }
    }
    #[test]
    fn rejects_ambiguous_windows_archive_names() {
        for name in [
            "/root",
            "C:/root",
            "a/../b",
            "a//b",
            "x\\y",
            "x:ads",
            "x/NUL.txt",
            "a/com1 .txt",
            "trailing.",
            "trailing ",
        ] {
            assert!(!validate_archive_path(name), "{name}");
        }
        assert!(validate_archive_path("Apache24/bin/httpd.exe"));
    }
}
