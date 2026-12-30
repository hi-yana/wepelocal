use crate::control::{self, Draft, Operation, Stage, State};
use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use wepelocal_core::runtime::RuntimeStore;

pub fn connect(root: &Path) -> io::Result<()> {
    if !root.exists() {
        let parent = root
            .parent()
            .ok_or_else(|| io::Error::other("Invalid data folder"))?;
        RuntimeStore::verify_location(parent).map_err(io::Error::other)?;
        fs::create_dir(root)?;
    }
    RuntimeStore::verify_location(root).map_err(io::Error::other)?;
    if control::probe(root).is_ok() {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Application folder missing"))?;
    let mut child = Command::new(dir.join("wepelocal-supervisor.exe"))
        .arg("--data-root")
        .arg(root)
        .creation_flags(0x08000000)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if control::probe(root).is_ok() {
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(io::Error::other("Cannot connect to the local supervisor"))
}

pub fn create(root: &Path, draft: Draft) -> io::Result<Uuid> {
    create_with_progress(root, draft, |_| {})
}

pub fn create_with_progress(
    root: &Path,
    draft: Draft,
    progress: impl FnMut(Stage),
) -> io::Result<Uuid> {
    let id = Uuid::new_v4();
    let state = control::create(root, id, draft)?;
    if wait(root, id, state, Some(progress))? != State::Online {
        return Err(io::Error::other("Site is not ready"));
    }
    Ok(id)
}

pub fn execute(root: &Path, operation: Operation) -> io::Result<State> {
    let id = Uuid::new_v4();
    wait(
        root,
        id,
        control::submit(root, id, operation)?,
        None::<fn(Stage)>,
    )
}

pub fn execute_with_progress(
    root: &Path,
    operation: Operation,
    progress: impl FnMut(Stage),
) -> io::Result<State> {
    let id = Uuid::new_v4();
    wait(
        root,
        id,
        control::submit(root, id, operation)?,
        Some(progress),
    )
}

fn wait(
    root: &Path,
    id: Uuid,
    mut state: State,
    mut progress: Option<impl FnMut(Stage)>,
) -> io::Result<State> {
    let mut previous = None;
    let limit = Instant::now() + Duration::from_secs(2400);
    while state == State::Running {
        if Instant::now() >= limit {
            return Err(io::Error::other(
                "Operation still pending. Check site status before retrying.",
            ));
        }
        thread::sleep(Duration::from_millis(250));
        if let Some(report) = &mut progress {
            match control::track(root, id) {
                Ok((next, stage)) => {
                    state = next;
                    if stage != previous
                        && let Some(value) = stage
                    {
                        report(value);
                        previous = stage;
                    }
                    continue;
                }
                // A supervisor kept running across an upgrade may only support Status.
                Err(_) => progress = None,
            }
        }
        state = control::status(root, id)?;
    }
    match state {
        State::Online | State::Stopped | State::Succeeded | State::Tool(_) => Ok(state),
        State::Busy => Err(io::Error::other(
            "Another operation is running. Try again when it finishes.",
        )),
        State::Failed(reason) => Err(io::Error::other(format!("WepeLocal: {reason:?}"))),
        _ => Err(io::Error::other(
            "Operation status unavailable. Refresh before retrying.",
        )),
    }
}
