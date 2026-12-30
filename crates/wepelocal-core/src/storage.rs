use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::{
    errors::{Error, Result},
    model::{SCHEMA_VERSION, Settings, Site, SiteId},
};

const MAX_STATE_BYTES: u64 = 1024 * 1024;

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::Invalid("data root must be absolute"));
        }
        safely_located(&root)?;
        Ok(Self { root })
    }

    pub fn settings(&self) -> Result<Option<Settings>> {
        let mut path = self.config()?;
        path.push("settings.json");
        let record: Option<Settings> = read(&path)?;
        if let Some(settings) = &record {
            settings.validate()?;
        }
        Ok(record)
    }

    // Mutations are serialized by the supervisor; this does not implement a writer lock.
    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        settings.validate()?;
        let dir = self.config()?;
        fs::create_dir_all(&dir)?;
        let path = dir.join("settings.json");
        if let Some(previous) = self.settings()? {
            replace_json(&dir.join("settings.json.bak"), &previous)?;
        }
        replace_json(&path, settings)
    }

    #[cfg(windows)]
    pub fn commit_site(&self, site: &Site) -> Result<()> {
        site.validate()?;
        let dir = self.sites()?;
        fs::create_dir_all(&dir)?;
        crate::runtime::RuntimeStore::verify_location(&dir)?;
        let dest = dir.join(format!("{}.json", site.id));
        let temp = dir.join(format!("{}.tmp", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        let result = (|| -> Result<()> {
            serde_json::to_writer_pretty(&mut file, site)?;
            file.sync_all()?;
            drop(file);
            crate::runtime::publish_without_replace(&temp, &dest)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    #[cfg(windows)]
    pub fn archive_site_record(&self, id: SiteId) -> Result<()> {
        self.site(id)?;
        let source = self.sites()?.join(format!("{id}.json"));
        let archive = self.root.join("archives");
        crate::runtime::RuntimeStore::verify_location(&archive)?;
        crate::runtime::publish_without_replace(&source, &archive.join(format!("{id}.json")))?;
        Ok(())
    }

    pub fn site(&self, id: SiteId) -> Result<Site> {
        let dir = self.sites()?;
        let site: Site = read(&dir.join(format!("{id}.json")))?.ok_or(Error::NotFound)?;
        site.validate()?;
        if site.id != id {
            return Err(Error::Invalid("site file identity mismatch"));
        }
        Ok(site)
    }

    pub fn list_sites(&self) -> Result<Vec<Site>> {
        let dir = self.sites()?;
        let items = match fs::read_dir(dir) {
            Ok(items) => items,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut sites = Vec::new();
        for entry in items {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|name| name.to_str())
                .and_then(|name| Uuid::parse_str(name).ok())
                .ok_or(Error::Invalid("invalid site filename"))?;
            sites.push(self.site(SiteId(id))?);
        }
        sites.sort_by(|a, b| a.slug.cmp(&b.slug).then_with(|| a.id.0.cmp(&b.id.0)));
        Ok(sites)
    }

    fn config(&self) -> Result<PathBuf> {
        let dir = self.root.join("config");
        safely_located(&dir)?;
        Ok(dir)
    }

    fn sites(&self) -> Result<PathBuf> {
        let dir = self.config()?.join("sites");
        safely_located(&dir)?;
        Ok(dir)
    }
}

pub(crate) fn safely_located(path: &Path) -> Result<()> {
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(part) {
            Ok(meta) => {
                #[cfg(windows)]
                let reparse = {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let reparse = meta.file_type().is_symlink();
                if reparse {
                    return Err(Error::Invalid(
                        "state path must not use a symlink or reparse point",
                    ));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    safely_located(path)?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(Error::Invalid("state exceeds size limit"));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let schema = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or(Error::Invalid("missing state schema version"))?;
    if schema != SCHEMA_VERSION {
        return Err(Error::Schema(schema));
    }
    Ok(Some(serde_json::from_value(value)?))
}

fn replace_json<T: Serialize>(path: &Path, record: &T) -> Result<()> {
    safely_located(path)?;
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer_pretty(&mut file, record)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    let result = result.and_then(|()| Ok(fs::rename(&temp, path)?));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CloseBehavior, ThemeMode};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("wepelocal-core-{}", Uuid::new_v4())))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn settings() -> Settings {
        Settings {
            schema_version: SCHEMA_VERSION,
            root_id: Uuid::new_v4(),
            theme_mode: ThemeMode::System,
            locale: "en-US".to_owned(),
            default_php: "8.4.29".to_owned().try_into().unwrap(),
            preferred_port_range: [8000.try_into().unwrap(), 8099.try_into().unwrap()],
            http_port: None,
            editor_path: None,
            db_version: "11.4.14".to_owned().try_into().unwrap(),
            db_port: 13306.try_into().unwrap(),
            close_behavior: CloseBehavior::Ask,
        }
    }
    #[test]
    fn settings_replacement_preserves_previous_snapshot() {
        let fixture = Fixture::new();
        let store = Store::open(fixture.0.clone()).unwrap();
        assert!(store.list_sites().unwrap().is_empty());
        let previous = settings();
        store.save_settings(&previous).unwrap();
        let mut updated = previous.clone();
        updated.theme_mode = ThemeMode::Dark;
        store.save_settings(&updated).unwrap();
        assert_eq!(store.settings().unwrap(), Some(updated));
        assert_eq!(
            read::<Settings>(&fixture.0.join("config/settings.json.bak")).unwrap(),
            Some(previous)
        );
    }
    #[test]
    fn unsupported_schema_is_not_overwritten() {
        let fixture = Fixture::new();
        let store = Store::open(fixture.0.clone()).unwrap();
        let dir = store.config().unwrap();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let future = r#"{"schema_version": 2}"#;
        fs::write(&path, future).unwrap();
        assert!(matches!(
            store.save_settings(&settings()),
            Err(Error::Schema(2))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), future);
    }
}
