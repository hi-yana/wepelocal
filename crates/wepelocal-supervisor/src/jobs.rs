use crate::{
    database::SharedDatabase,
    sites::{Draft, Sites},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use uuid::Uuid;
use wepelocal_core::{
    errors::Error,
    runtime::{Manifest, RuntimeCache, RuntimeStore},
    storage::Store,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    Apache,
    Php,
    Mariadb,
    WpCli,
    #[serde(rename = "wordpress")]
    WordPress,
    Adminer,
}
impl Runtime {
    fn id(self) -> &'static str {
        match self {
            Self::Apache => "apache",
            Self::Php => "php",
            Self::Mariadb => "mariadb",
            Self::WpCli => "wp-cli",
            Self::WordPress => "wordpress",
            Self::Adminer => "adminer",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    PrepareRuntime {
        runtime: Runtime,
        allow_download: bool,
    },
    CheckDatabase,
    RecoverDatabase,
    Start {
        site: Uuid,
    },
    Stop {
        site: Uuid,
    },
    StopAll,
    Adminer {
        site: Uuid,
    },
    CloseAdminer,
    AdminerStatus,
    Delete {
        site: Uuid,
        confirmation: String,
    },
    Theme {
        mode: wepelocal_core::model::ThemeMode,
    },
    Inspect {
        site: Uuid,
    },
    SetHttpPort {
        port: Option<wepelocal_core::model::Port>,
    },
    #[serde(skip)]
    Create {
        site: Uuid,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    RuntimeMissing,
    Integrity,
    UnsafeRuntimeLocation,
    Download,
    SettingsRequired,
    DatabaseVersionMismatch,
    DatabasePortBusy,
    DatabaseRecoveryRequired,
    Database,
    Storage,
    Worker,
    InvalidFields,
    DuplicateSite,
    SitePortBusy,
    WordPress,
    Apache,
    Http,
    ForcedStop,
    StopSiteFirst,
    Confirmation,
    UnsafeDelete,
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::RuntimeMissing => Self::RuntimeMissing,
            Error::DownloadIntegrity => Self::Integrity,
            Error::UnsafeRuntimeLocation => Self::UnsafeRuntimeLocation,
            Error::Download(_) => Self::Download,
            _ => Self::Storage,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Succeeded,
    Online,
    Tool(u16),
    Stopped,
    Failed(Failure),
    Busy,
    Unknown,
    InvalidId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Preparing(Runtime),
    Database,
    Allocate,
    Extract,
    Install,
    Permalinks,
    VerifyInstall,
    StartApache,
    CheckHttp,
    Commit,
    StopApache,
    StopDatabase,
    ArchiveSite,
    RemoveDatabase,
}

// Status requests must not wait on the worker's long-lived Sites lock.
#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<Mutex<Option<Stage>>>);
impl Progress {
    pub(crate) fn report(&self, stage: Stage) {
        if let Ok(mut current) = self.0.lock() {
            *current = Some(stage);
        }
    }
}

pub(crate) struct Jobs {
    current: Option<Job>,
    sites: Arc<Mutex<Sites>>,
}
struct Job {
    progress: Progress,
    id: Uuid,
    operation: Operation,
    state: State,
    worker: Option<JoinHandle<Result<State, Failure>>>,
}
impl Jobs {
    pub(crate) fn new() -> Self {
        Self {
            current: None,
            sites: Arc::default(),
        }
    }
    pub(crate) fn refresh(&mut self) {
        if let Some(job) = &mut self.current
            && job
                .worker
                .as_ref()
                .is_some_and(|worker| worker.is_finished())
            && let Some(worker) = job.worker.take()
        {
            job.state = match worker.join() {
                Ok(Ok(state)) => state,
                Ok(Err(error)) => State::Failed(error),
                Err(_) => State::Failed(Failure::Worker),
            };
        }
    }
    pub(crate) fn status(&self, id: Uuid) -> State {
        self.current
            .as_ref()
            .filter(|job| job.id == id)
            .map_or(State::Unknown, |job| job.state)
    }
    pub(crate) fn stage(&self, id: Uuid) -> Option<Stage> {
        let job = self
            .current
            .as_ref()
            .filter(|job| job.id == id && job.state == State::Running)?;
        *job.progress.0.lock().ok()?
    }
    pub(crate) fn is_running(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|job| job.worker.is_some())
    }
    pub(crate) fn has_sites(&self) -> bool {
        self.sites
            .try_lock()
            .is_ok_and(|mut sites| sites.reconcile())
    }
    pub(crate) fn submit(&mut self, root: &Path, id: Uuid, operation: Operation) -> State {
        self.enqueue(root, id, operation, None)
    }
    pub(crate) fn enqueue(
        &mut self,
        root: &Path,
        id: Uuid,
        operation: Operation,
        draft: Option<Draft>,
    ) -> State {
        if id.is_nil() || matches!(operation, Operation::Create { .. }) != draft.is_some() {
            return State::InvalidId;
        }
        if let Some(job) = &self.current
            && job.id == id
        {
            return if job.operation == operation {
                job.state
            } else {
                State::InvalidId
            };
        }
        if self.is_running() {
            return State::Busy;
        }
        let root = root.to_owned();
        let sites = Arc::clone(&self.sites);
        let progress = Progress::default();
        let reporter = progress.clone();
        let worker_operation = operation.clone();
        let (worker, state) = match thread::Builder::new()
            .name("wepelocal-operation".into())
            .spawn(move || {
                let mut sites = sites.lock().map_err(|_| Failure::Worker)?;
                sites.reconcile();
                sites.progress = reporter;
                match worker_operation {
                    Operation::Create { site } => {
                        sites.create(&root, site, draft.ok_or(Failure::InvalidFields)?)
                    }
                    Operation::Start { site } => sites.start(&root, site),
                    Operation::Stop { site } => sites.stop(site),
                    Operation::StopAll => sites.stop_all(),
                    Operation::Adminer { site } => sites.open_adminer(&root, site),
                    Operation::CloseAdminer => sites.close_adminer(),
                    Operation::AdminerStatus => Ok(sites.tool_status()),
                    Operation::Delete { site, confirmation } => {
                        sites.delete(&root, site, &confirmation)
                    }
                    Operation::Theme { mode } => crate::sites::set_theme(&root, mode),
                    Operation::SetHttpPort { port } => crate::sites::set_http_port(&root, port),
                    Operation::Inspect { site } => sites.inspect(site),
                    Operation::PrepareRuntime {
                        runtime,
                        allow_download,
                    } => {
                        prepare(&root, runtime, allow_download)?;
                        Ok(State::Succeeded)
                    }
                    Operation::CheckDatabase | Operation::RecoverDatabase => {
                        if sites.running() {
                            return Ok(State::Busy);
                        }
                        RuntimeStore::new(root.clone())?.installed("mariadb")?;
                        let settings = Store::open(root.clone())?
                            .settings()?
                            .ok_or(Failure::SettingsRequired)?;
                        if settings.db_version != Manifest::builtin()?.find("mariadb")?.version {
                            return Err(Failure::DatabaseVersionMismatch);
                        }
                        let mut db = SharedDatabase::open(root, settings.db_port.into())
                            .map_err(db_failure)?;
                        if worker_operation == Operation::RecoverDatabase {
                            db.recover().map_err(db_failure)?;
                        } else {
                            db.acquire().map_err(db_failure)?;
                            db.release().map_err(db_failure)?;
                        }
                        Ok(State::Succeeded)
                    }
                }
            }) {
            Ok(worker) => (Some(worker), State::Running),
            Err(_) => (None, State::Failed(Failure::Worker)),
        };
        self.current = Some(Job {
            progress,
            id,
            operation,
            worker,
            state,
        });
        state
    }
}
impl Drop for Jobs {
    fn drop(&mut self) {
        if let Some(worker) = self.current.as_mut().and_then(|job| job.worker.take()) {
            let _ = worker.join();
        }
    }
}

pub(crate) fn prepare(root: &Path, runtime: Runtime, allow_download: bool) -> Result<(), Failure> {
    let store = RuntimeStore::new(root.to_owned())?;
    let id = runtime.id();
    if runtime != Runtime::WordPress {
        match store.installed(id) {
            Ok(_) => return Ok(()),
            Err(Error::RuntimeMissing) => {}
            Err(err) => return Err(err.into()),
        }
    }
    let cache = RuntimeCache::new(root)?;
    let source = if allow_download {
        cache.fetch(id)?
    } else {
        cache.cached(id)?
    };
    if runtime != Runtime::WordPress {
        store.prepare(id, Some(&source))?;
    }
    Ok(())
}

pub(crate) fn db_failure(error: io::Error) -> Failure {
    if error.kind() == io::ErrorKind::AddrInUse {
        Failure::DatabasePortBusy
    } else if error
        .get_ref()
        .is_some_and(|source| source.is::<crate::database::RecoveryRequired>())
    {
        Failure::DatabaseRecoveryRequired
    } else {
        Failure::Database
    }
}
