use crate::{
    apache::Apache,
    database::SharedDatabase,
    jobs::{Failure, Progress, Runtime, Stage, State, db_failure, prepare},
    wordpress::{self, InstallInput},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    net::{Ipv4Addr, TcpListener},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use wepelocal_core::{
    model::{
        CloseBehavior, Port, SCHEMA_VERSION, Settings, Site, SiteId, ThemeMode, is_uuid_label,
        validate_slug,
    },
    runtime::{Manifest, RuntimeStore},
    storage::Store,
};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub slug: String,
    pub title: String,
    pub user: String,
    pub email: String,
    pub password: String,
    pub allow_download: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_http_port: Option<u16>,
}
impl Drop for Draft {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

#[derive(Default)]
pub(crate) struct Sites {
    pub(crate) progress: Progress,
    servers: HashMap<Uuid, Apache>,
    database: Option<SharedDatabase>,
    tool: Option<(Uuid, Apache)>,
}

fn settings(root: &Path, store: &Store, manifest: &Manifest) -> Result<Settings, Failure> {
    if let Some(settings) = store.settings()? {
        if settings.db_version != manifest.find("mariadb")?.version {
            return Err(Failure::DatabaseVersionMismatch);
        }
        return Ok(settings);
    }
    if !store.list_sites()?.is_empty() || root.join("data/mariadb").exists() {
        return Err(Failure::SettingsRequired);
    }
    let port = (13306..13406)
        .find(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok())
        .ok_or(Failure::DatabasePortBusy)?;
    let settings = Settings {
        schema_version: SCHEMA_VERSION,
        root_id: Uuid::new_v4(),
        theme_mode: ThemeMode::System,
        locale: "en-US".into(),
        default_php: manifest.find("php")?.version.clone(),
        preferred_port_range: [8000.try_into()?, 8999.try_into()?],
        http_port: None,
        editor_path: None,
        db_version: manifest.find("mariadb")?.version.clone(),
        db_port: port.try_into()?,
        close_behavior: CloseBehavior::Ask,
    };
    store.save_settings(&settings)?;
    Ok(settings)
}

pub(crate) fn set_theme(root: &Path, mode: ThemeMode) -> Result<State, Failure> {
    RuntimeStore::verify_location(root)?;
    let store = Store::open(root.to_owned())?;
    let mut options = settings(root, &store, &Manifest::builtin()?)?;
    options.theme_mode = mode;
    store.save_settings(&options)?;
    Ok(State::Succeeded)
}

pub(crate) fn set_http_port(root: &Path, port: Option<Port>) -> Result<State, Failure> {
    RuntimeStore::verify_location(root)?;
    let store = Store::open(root.to_owned())?;
    let mut options = settings(root, &store, &Manifest::builtin()?)?;
    if let Some(port) = port {
        check_port(
            u16::from(port),
            Some(u16::from(options.db_port)),
            &store.list_sites()?,
        )?;
    }
    options.http_port = port;
    store.save_settings(&options)?;
    Ok(State::Succeeded)
}

fn check_port(port: u16, db_port: Option<u16>, sites: &[Site]) -> Result<u16, Failure> {
    if db_port == Some(port)
        || sites.iter().any(|site| u16::from(site.port) == port)
        || TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
    {
        return Err(Failure::SitePortBusy);
    }
    Ok(port)
}

fn choose_port(options: Option<&Settings>, sites: &[Site]) -> Result<u16, Failure> {
    let db_port = options.map(|value| u16::from(value.db_port));
    if let Some(port) = options.and_then(|value| value.http_port) {
        return check_port(u16::from(port), db_port, sites);
    }
    let [first, last] = options.map_or([8000, 8999], |value| {
        value.preferred_port_range.map(u16::from)
    });
    [80, 8080]
        .into_iter()
        .chain(first..=last)
        .find_map(|port| check_port(port, db_port, sites).ok())
        .ok_or(Failure::SitePortBusy)
}

fn choose_slug(root: &Path, requested: &str, sites: &[Site]) -> Result<String, Failure> {
    validate_slug(requested).map_err(|_| Failure::InvalidFields)?;
    if is_uuid_label(requested) {
        return Err(Failure::InvalidFields);
    }
    let parent = root.join("sites");
    let mut taken = std::collections::HashSet::new();
    taken.extend(sites.iter().map(|site| site.slug.to_ascii_lowercase()));
    match fs::symlink_metadata(&parent) {
        Ok(_) => {
            RuntimeStore::verify_location(&parent)?;
            for entry in fs::read_dir(&parent).map_err(|_| Failure::Storage)? {
                taken.insert(
                    entry
                        .map_err(|_| Failure::Storage)?
                        .file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase(),
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Storage),
    }
    for index in 1..=10_000 {
        let slug = if index == 1 {
            requested.to_owned()
        } else {
            let suffix = format!("-{index}");
            let base = requested[..requested.len().min(48 - suffix.len())].trim_end_matches('-');
            format!("{base}{suffix}")
        };
        if !is_uuid_label(&slug) && !taken.contains(&slug) {
            return Ok(slug);
        }
    }
    Err(Failure::DuplicateSite)
}

/// Preview does not reserve files or ports. Creation repeats these checks in the supervisor.
pub fn preview_site(root: &Path, slug: &str) -> Result<(String, u16), Failure> {
    let store = Store::open(root.to_owned())?;
    let settings = store.settings()?;
    let sites = store.list_sites()?;
    Ok((
        choose_slug(root, slug, &sites)?,
        choose_port(settings.as_ref(), &sites)?,
    ))
}

impl Sites {
    pub(crate) fn running(&self) -> bool {
        !self.servers.is_empty() || self.tool.is_some()
    }
    pub(crate) fn reconcile(&mut self) -> bool {
        if self.running() {
            let lost = self
                .database
                .as_ref()
                .is_none_or(|db| db.owned_listener().is_err());
            if self
                .tool
                .as_ref()
                .is_some_and(|(_, tool)| lost || !tool.alive())
            {
                let _ = self.close_adminer();
            }
            let gone: Vec<_> = self
                .servers
                .iter()
                .filter_map(|(id, server)| (lost || !server.alive()).then_some(*id))
                .collect();
            for id in gone {
                let _ = self.stop(id);
            }
        }
        self.running()
    }
    pub(crate) fn inspect(&self, id: Uuid) -> Result<State, Failure> {
        match self.servers.get(&id) {
            Some(server) if server.healthy() => Ok(State::Online),
            Some(_) => Err(Failure::Http),
            None => Ok(State::Stopped),
        }
    }
    fn acquire(&mut self, root: &Path, settings: &Settings) -> Result<(), Failure> {
        self.progress.report(Stage::Database);
        if self.database.is_none() {
            let mut db = SharedDatabase::open(root.to_owned(), settings.db_port.into())
                .map_err(db_failure)?;
            db.acquire().map_err(db_failure)?;
            self.database = Some(db);
        } else if let Some(db) = self.database.as_mut() {
            db.acquire().map_err(db_failure)?;
        }
        Ok(())
    }
    fn release(&mut self) -> Result<(), Failure> {
        let db = self.database.as_mut().ok_or(Failure::Database)?;
        if db.active_leases() == 1 {
            self.progress.report(Stage::StopDatabase);
        }
        let result = db.release().map_err(db_failure);
        if db.active_leases() == 0 {
            self.database.take();
        }
        result
    }
    pub(crate) fn stop(&mut self, id: Uuid) -> Result<State, Failure> {
        if let Some(server) = self.servers.remove(&id) {
            self.progress.report(Stage::StopApache);
            let result = server.stop();
            drop(server);
            self.release()?;
            result?;
        }
        Ok(State::Stopped)
    }
    pub(crate) fn stop_all(&mut self) -> Result<State, Failure> {
        let ids: Vec<_> = self.servers.keys().copied().collect();
        let mut status = self.close_adminer();
        for id in ids {
            if let Err(err) = self.stop(id) {
                status = Err(err);
            }
        }
        status
    }
    pub(crate) fn tool_status(&self) -> State {
        self.tool
            .as_ref()
            .map_or(State::Stopped, |(_, tool)| State::Tool(tool.port()))
    }

    pub(crate) fn open_adminer(&mut self, root: &Path, id: Uuid) -> Result<State, Failure> {
        let store = Store::open(root.to_owned())?;
        let site = store.site(SiteId(id))?;
        site.verify_folder(&site.folder(root)?)?;
        if let Some((existing, tool)) = &self.tool
            && *existing == id
            && tool.alive()
        {
            return Ok(State::Tool(tool.port()));
        }
        self.progress.report(Stage::Preparing(Runtime::Adminer));
        prepare(root, Runtime::Adminer, false)?;
        self.close_adminer()?;
        let options = settings(root, &store, &Manifest::builtin()?)?;
        self.acquire(root, &options)?;
        self.progress.report(Stage::StartApache);
        match Apache::adminer(root, &site, options.db_port.into()) {
            Ok(tool) => {
                let port = tool.port();
                self.tool = Some((id, tool));
                Ok(State::Tool(port))
            }
            Err(error) => {
                self.release()?;
                Err(error)
            }
        }
    }

    pub(crate) fn close_adminer(&mut self) -> Result<State, Failure> {
        if let Some((_, tool)) = self.tool.take() {
            self.progress.report(Stage::StopApache);
            let outcome = tool.stop();
            drop(tool);
            self.release()?;
            outcome?;
        }
        Ok(State::Stopped)
    }

    pub(crate) fn delete(
        &mut self,
        root: &Path,
        id: Uuid,
        confirmation: &str,
    ) -> Result<State, Failure> {
        let store = Store::open(root.to_owned())?;
        let site = store.site(SiteId(id))?;
        if confirmation != site.slug {
            return Err(Failure::Confirmation);
        }
        if self.servers.contains_key(&id)
            || self.tool.as_ref().is_some_and(|(active, _)| *active == id)
        {
            return Err(Failure::StopSiteFirst);
        }
        RuntimeStore::verify_location(root)?;
        let original = site.folder(root)?;
        let archive_dir = root.join("archives");
        fs::create_dir_all(&archive_dir).map_err(|_| Failure::Storage)?;
        RuntimeStore::verify_location(&archive_dir)?;
        let archive = archive_dir.join(id.to_string());
        let exists = |path: &Path| path.try_exists().map_err(|_| Failure::Storage);
        let move_files = match (exists(&original)?, exists(&archive)?) {
            (true, false) => true,
            (false, true) => false,
            _ => return Err(Failure::UnsafeDelete),
        };
        let folder = if move_files { &original } else { &archive };
        site.verify_folder(folder)
            .map_err(|_| Failure::UnsafeDelete)?;
        RuntimeStore::verify_tree(folder).map_err(|_| Failure::UnsafeDelete)?;
        crate::pipe::security::verify_private_directory(folder)
            .map_err(|_| Failure::UnsafeDelete)?;
        if exists(&archive_dir.join(format!("{id}.json")))? {
            return Err(Failure::UnsafeDelete);
        }
        let datadir = root.join("data/mariadb");
        RuntimeStore::verify_location(&datadir).map_err(|_| Failure::UnsafeDelete)?;
        let schema = datadir.join(&site.db_name);
        if exists(&schema)? {
            RuntimeStore::verify_tree(&schema).map_err(|_| Failure::UnsafeDelete)?;
            for entry in fs::read_dir(&schema).map_err(|_| Failure::UnsafeDelete)? {
                let entry = entry.map_err(|_| Failure::UnsafeDelete)?;
                if !entry
                    .file_type()
                    .map_err(|_| Failure::UnsafeDelete)?
                    .is_file()
                    || entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("isl"))
                {
                    return Err(Failure::UnsafeDelete);
                }
            }
        } else if move_files {
            return Err(Failure::UnsafeDelete);
        }
        let options = settings(root, &store, &Manifest::builtin()?)?;
        self.acquire(root, &options)?;
        let result: Result<State, Failure> = (|| {
            if move_files {
                self.progress.report(Stage::ArchiveSite);
                // Windows rename does not replace an existing directory.
                fs::rename(&original, &archive).map_err(|_| Failure::Storage)?;
            }
            self.progress.report(Stage::RemoveDatabase);
            self.database
                .as_ref()
                .ok_or(Failure::Database)?
                .drop_site(id)
                .map_err(db_failure)?;
            store.archive_site_record(SiteId(id))?;
            Ok(State::Succeeded)
        })();
        let released = self.release();
        let outcome = result?;
        released?;
        Ok(outcome)
    }

    pub(crate) fn start(&mut self, root: &Path, id: Uuid) -> Result<State, Failure> {
        if self.servers.contains_key(&id) {
            return self.inspect(id);
        }
        RuntimeStore::verify_location(root)?;
        let store = Store::open(root.to_owned())?;
        let site = store.site(SiteId(id))?;
        let manifest = Manifest::builtin()?;
        if site.php_version != manifest.find("php")?.version {
            return Err(Failure::RuntimeMissing);
        }
        let settings = settings(root, &store, &manifest)?;
        self.acquire(root, &settings)?;
        match Apache::start(root, &site, false, &self.progress) {
            Ok(server) => {
                self.servers.insert(id, server);
                Ok(State::Online)
            }
            Err(err) => {
                self.release()?;
                Err(err)
            }
        }
    }
    pub(crate) fn create(&mut self, root: &Path, id: Uuid, draft: Draft) -> Result<State, Failure> {
        RuntimeStore::verify_location(root)?;
        let store = Store::open(root.to_owned())?;
        let sites = store.list_sites()?;
        if sites.iter().any(|site| site.id.0 == id) {
            return Err(Failure::DuplicateSite);
        }
        let slug = choose_slug(root, &draft.slug, &sites)?;
        if draft.expected_http_port.is_some() && slug != draft.slug {
            return Err(Failure::DuplicateSite);
        }
        let manifest = Manifest::builtin()?;
        let settings = settings(root, &store, &manifest)?;
        let port = choose_port(Some(&settings), &sites)?;
        if draft
            .expected_http_port
            .is_some_and(|expected| expected != port)
        {
            return Err(Failure::SitePortBusy);
        }
        let input = InstallInput {
            title: &draft.title,
            port,
            admin_user: &draft.user,
            admin_email: &draft.email,
            admin_password: &draft.password,
        };
        wordpress::validate(&input).map_err(|_| Failure::InvalidFields)?;
        for runtime in [
            Runtime::Apache,
            Runtime::Php,
            Runtime::WpCli,
            Runtime::WordPress,
            Runtime::Mariadb,
        ] {
            self.progress.report(Stage::Preparing(runtime));
            prepare(root, runtime, draft.allow_download)?;
        }
        for dir in ["sites", "data", "data/transactions"] {
            let path = root.join(dir);
            fs::create_dir_all(&path).map_err(|_| Failure::Storage)?;
            RuntimeStore::verify_location(&path)?;
        }
        let stage = root.join("sites").join(&slug);
        if stage.try_exists().map_err(|_| Failure::Storage)? {
            return Err(Failure::DuplicateSite);
        }
        let journal = root.join("data/transactions").join(format!("{id}.pending"));
        let mut record = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&journal)
            .map_err(|_| Failure::Storage)?;
        writeln!(record, "{id} {slug} {port}")
            .and_then(|()| record.sync_all())
            .map_err(|_| Failure::Storage)?;
        drop(record);
        self.acquire(root, &settings)?;
        let result = (|| {
            self.progress.report(Stage::Allocate);
            let db = self
                .database
                .as_ref()
                .ok_or(Failure::Database)?
                .allocate_site(id)
                .map_err(db_failure)?;
            wordpress::install_with_progress(root, &stage, &db, input, Some(&slug), &self.progress)
                .map_err(|_| Failure::WordPress)?;
            let mut marker = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(stage.join(".wepelocal-site"))
                .map_err(|_| Failure::Storage)?;
            write!(marker, "{id}")
                .and_then(|()| marker.sync_all())
                .map_err(|_| Failure::Storage)?;
            drop(marker);
            let site = Site {
                schema_version: SCHEMA_VERSION,
                id: SiteId(id),
                slug: slug.clone(),
                display_name: draft.title.clone(),
                wp_version: Some(manifest.find("wordpress")?.version.clone()),
                php_version: manifest.find("php")?.version.clone(),
                host: Ipv4Addr::LOCALHOST,
                port: port.try_into()?,
                relative_docroot: format!("sites/{slug}/public"),
                db_name: db.name().into(),
                db_user: db.user().into(),
                secret_ref: id,
                created_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| Failure::Storage)?
                    .as_secs()
                    .to_string(),
                debug_enabled: false,
            };
            site.validate()?;
            let server = Apache::start(root, &site, true, &self.progress)?;
            self.progress.report(Stage::Commit);
            if let Err(err) = store.commit_site(&site) {
                let _ = server.stop();
                return Err(err.into());
            }
            self.servers.insert(id, server);
            let _ = fs::remove_file(journal);
            Ok(State::Online)
        })();
        if result.is_err() {
            self.release()?;
        }
        result
    }
}
#[cfg(test)]
mod tests;

impl Drop for Sites {
    fn drop(&mut self) {
        let _ = self.stop_all();
    }
}
