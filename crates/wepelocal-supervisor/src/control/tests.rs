use super::*;
use std::net::{Ipv4Addr, TcpListener};
use wepelocal_core::{
    model::{CloseBehavior, SCHEMA_VERSION, Settings, ThemeMode},
    runtime::Manifest,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        let root = std::env::temp_dir().join(format!("wepelocal-control-test-{}", Uuid::new_v4()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait(root: &Path, id: Uuid, timeout: Duration) -> io::Result<State> {
    let deadline = Instant::now() + timeout;
    loop {
        let state = status(root, id)?;
        if state != State::Running || Instant::now() >= deadline {
            return Ok(state);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn progress_is_scoped_to_the_active_request() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let root = &fixture.0;
    let mut jobs = Jobs::new();
    let id = Uuid::new_v4();
    let draft = Draft {
        slug: "progress".into(),
        title: "Progress".into(),
        user: "fixture".into(),
        email: "test@example.test".into(),
        password: Uuid::new_v4().to_string(),
        allow_download: false,
        expected_http_port: None,
    };
    let state = jobs.enqueue(root, id, Operation::Create { site: id }, Some(draft));
    assert_eq!(state, State::Running);
    let deadline = Instant::now() + Duration::from_secs(5);
    while jobs.stage(id).is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let frame = serde_json::to_vec(&Reply {
        version: VERSION,
        ready: true,
        state: Some(state),
        stage: jobs.stage(id),
    })?;
    let reply: Reply = serde_json::from_slice(&frame)?;
    assert_eq!(reply.stage, Some(Stage::Preparing(Runtime::Apache)));
    assert_eq!(jobs.stage(Uuid::new_v4()), None);
    let deadline = Instant::now() + Duration::from_secs(5);
    while jobs.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        jobs.refresh();
    }
    assert_eq!(jobs.status(id), State::Failed(Failure::RuntimeMissing));
    assert_eq!(jobs.stage(id), None);
    Ok(())
}

#[test]
fn job_wire_format_rejects_unrecognized_runtime_and_extra_fields() {
    assert!(
        serde_json::from_str::<Operation>(
            r#"{"prepare_runtime":{"runtime":"arbitrary.exe","allow_download":false}}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Operation>(
            r#"{"prepare_runtime":{"runtime":"wp-cli","allow_download":false,"path":"C:/test"}}"#
        )
        .is_err()
    );
}

#[test]
fn offline_job_fails_on_empty_cache_and_retains_its_result() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut jobs = Jobs::new();
    let id = Uuid::new_v4();
    let op = Operation::PrepareRuntime {
        runtime: Runtime::WpCli,
        allow_download: false,
    };
    assert_eq!(jobs.submit(&fixture.0, id, op.clone()), State::Running);
    assert_eq!(
        jobs.submit(&fixture.0, Uuid::new_v4(), op.clone()),
        State::Busy
    );
    assert_eq!(
        jobs.submit(&fixture.0, id, Operation::CheckDatabase),
        State::InvalidId
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while jobs.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        jobs.refresh();
    }
    assert_eq!(jobs.status(id), State::Failed(Failure::RuntimeMissing));
    assert_eq!(
        jobs.submit(&fixture.0, id, op),
        State::Failed(Failure::RuntimeMissing)
    );
    assert!(!fixture.0.join("cache").exists());
    Ok(())
}

#[test]
fn corrupt_cache_is_preserved_and_never_installed() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let cache = fixture.0.join("cache/downloads");
    fs::create_dir_all(&cache)?;
    let manifest = Manifest::builtin().map_err(io::Error::other)?;
    let file = manifest
        .find("wp-cli")
        .map_err(io::Error::other)?
        .url
        .rsplit('/')
        .next()
        .ok_or_else(|| io::Error::other("missing filename"))?;
    let path = cache.join(file);
    fs::write(&path, b"invalid fixture")?;
    let mut jobs = Jobs::new();
    let id = Uuid::new_v4();
    let operation = Operation::PrepareRuntime {
        runtime: Runtime::WpCli,
        allow_download: true,
    };
    assert_eq!(jobs.submit(&fixture.0, id, operation), State::Running);
    let deadline = Instant::now() + Duration::from_secs(5);
    while jobs.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        jobs.refresh();
    }
    assert_eq!(jobs.status(id), State::Failed(Failure::Integrity));
    assert_eq!(fs::read(path)?, b"invalid fixture");
    assert!(!fixture.0.join("runtime").exists());
    Ok(())
}

#[test]
#[ignore = "requires WEPELOCAL_MARIADB_FIXTURE_ZIP pointing to the pinned local archive"]
fn live_supervisor_prepares_offline_and_checks_database() -> io::Result<()> {
    let archive = std::env::var_os("WEPELOCAL_MARIADB_FIXTURE_ZIP")
        .ok_or_else(|| io::Error::other("fixture archive missing"))?;
    let fixture = Fixture::new()?;
    let root = &fixture.0;
    let manifest = Manifest::builtin().map_err(io::Error::other)?;
    let database = manifest.find("mariadb").map_err(io::Error::other)?;
    let cache = root.join("cache/downloads");
    fs::create_dir_all(&cache)?;
    let file = database
        .url
        .rsplit('/')
        .next()
        .ok_or_else(|| io::Error::other("missing filename"))?;
    fs::copy(archive, cache.join(file))?;
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = occupied.local_addr()?.port();
    let settings = Settings {
        schema_version: SCHEMA_VERSION,
        root_id: Uuid::new_v4(),
        theme_mode: ThemeMode::System,
        locale: "en-US".into(),
        default_php: manifest
            .find("php")
            .map_err(io::Error::other)?
            .version
            .clone(),
        preferred_port_range: [
            8000.try_into().map_err(io::Error::other)?,
            8100.try_into().map_err(io::Error::other)?,
        ],
        http_port: None,
        editor_path: None,
        db_version: database.version.clone(),
        db_port: port.try_into().map_err(io::Error::other)?,
        close_behavior: CloseBehavior::Ask,
    };
    Store::open(root.clone())
        .and_then(|store| store.save_settings(&settings))
        .map_err(io::Error::other)?;
    std::thread::scope(|scope| -> io::Result<()> {
        let server = scope.spawn(|| serve(root));
        let deadline = Instant::now() + Duration::from_secs(5);
        while probe(root).is_err() {
            if Instant::now() >= deadline {
                return Err(io::Error::other("supervisor not ready"));
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(root_lock(&root_path(root)?).is_err());
        let install = Uuid::new_v4();
        let prepare = Operation::PrepareRuntime {
            runtime: Runtime::Mariadb,
            allow_download: false,
        };
        assert_eq!(submit(root, install, prepare)?, State::Running);
        assert_eq!(
            wait(root, install, Duration::from_secs(120))?,
            State::Succeeded
        );
        let check = Uuid::new_v4();
        assert_eq!(
            submit(root, check, Operation::CheckDatabase)?,
            State::Running
        );
        assert_eq!(
            wait(root, check, Duration::from_secs(10))?,
            State::Failed(Failure::DatabasePortBusy)
        );
        assert!(occupied.local_addr().is_ok());
        assert!(!root.join("data/mariadb").exists());
        drop(occupied);
        let check = Uuid::new_v4();
        assert_eq!(
            submit(root, check, Operation::CheckDatabase)?,
            State::Running
        );
        assert_eq!(
            wait(root, check, Duration::from_secs(90))?,
            State::Succeeded
        );
        assert!(!root.join("data/mariadb-private/server-active").exists());
        TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        server
            .join()
            .map_err(|_| io::Error::other("supervisor thread panicked"))?
    })
}
