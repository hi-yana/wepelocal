use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf, Prefix},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use wepelocal_core::storage::Store;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

use crate::{
    jobs::Jobs,
    pipe::{self, Connection, Listener, PipeName},
};
pub use crate::{
    jobs::{Failure, Operation, Runtime, Stage, State},
    sites::Draft,
};
use zeroize::Zeroizing;

const VERSION: u16 = 1;
const STEP: Duration = Duration::from_secs(1);
const IDLE: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Ping,
    Submit { id: Uuid, operation: Operation },
    Create { id: Uuid, draft: Draft },
    Status { id: Uuid },
    Track { id: Uuid },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u16,
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u16,
    ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<Stage>,
}

fn root_path(root: &Path) -> io::Result<PathBuf> {
    Store::open(root.to_owned()).map_err(io::Error::other)?;
    let canonical = fs::canonicalize(root)?;
    if !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "data root is not a directory",
        ));
    }
    if matches!(canonical.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)))
    {
        // External Windows runtimes accept DOS drive paths, not verbatim paths.
        use std::os::windows::ffi::OsStringExt;
        let wide = canonical
            .as_os_str()
            .encode_wide()
            .skip(4)
            .collect::<Vec<_>>();
        return Ok(std::ffi::OsString::from_wide(&wide).into());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "data root must be on a DOS drive",
    ))
}

fn name(root: &Path) -> PipeName {
    let mut hash = Sha256::new();
    for c in root.as_os_str().encode_wide() {
        hash.update(c.to_le_bytes());
    }
    PipeName::for_root(hash.finalize().into())
}

fn root_lock(root: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join(".wepelocal-supervisor.lock"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("unsafe supervisor lock"));
    }
    Ok(file)
}

fn request(root: &Path, action: Action) -> io::Result<Reply> {
    let mut conn = Connection::connect(&name(&root_path(root)?), STEP).map_err(io::Error::other)?;
    let request = Zeroizing::new(serde_json::to_vec(&Request {
        version: VERSION,
        action,
    })?);
    conn.write_frame(&request, STEP).map_err(io::Error::other)?;
    let reply = conn.read_frame(STEP).map_err(io::Error::other)?;
    let reply: Reply =
        serde_json::from_slice(&reply).map_err(|_| io::Error::other("invalid supervisor reply"))?;
    if reply.version != VERSION || !reply.ready {
        return Err(io::Error::other("incompatible supervisor protocol"));
    }
    Ok(reply)
}

pub fn create(root: &Path, id: Uuid, draft: Draft) -> io::Result<State> {
    job_request(root, Action::Create { id, draft })
}

pub fn probe(root: &Path) -> io::Result<()> {
    request(root, Action::Ping).map(|_| ())
}

/// Submits one operation. Reuse `id` when retrying an uncertain submission.
pub fn submit(root: &Path, id: Uuid, operation: Operation) -> io::Result<State> {
    job_request(root, Action::Submit { id, operation })
}

/// The most recent operation is retained until a new job is accepted or the supervisor exits.
pub fn status(root: &Path, id: Uuid) -> io::Result<State> {
    job_request(root, Action::Status { id })
}

pub(crate) fn track(root: &Path, id: Uuid) -> io::Result<(State, Option<Stage>)> {
    let reply = request(root, Action::Track { id })?;
    Ok((
        reply
            .state
            .ok_or_else(|| io::Error::other("missing operation state"))?,
        reply.stage,
    ))
}

fn job_request(root: &Path, action: Action) -> io::Result<State> {
    request(root, action)?
        .state
        .ok_or_else(|| io::Error::other("missing operation state"))
}

pub fn serve(root: &Path) -> io::Result<()> {
    let root = root_path(root)?;
    let _lock = root_lock(&root)?;
    let mut listener = Listener::bind(&name(&root)).map_err(io::Error::other)?;
    let mut jobs = Jobs::new();
    let mut last_query = Instant::now();
    loop {
        let was_running = jobs.is_running();
        jobs.refresh();
        if was_running || jobs.has_sites() {
            last_query = Instant::now();
        } else if last_query.elapsed() >= IDLE {
            break;
        }
        match listener.accept(STEP) {
            Ok(mut conn) => {
                if handle_session(&mut conn, &root, &mut jobs).is_ok() {
                    last_query = Instant::now();
                }
            }
            Err(pipe::Error::TimedOut) => {}
            Err(err) => return Err(io::Error::other(err)),
        }
    }
    Ok(())
}

fn handle_session(conn: &mut Connection<'_>, root: &Path, jobs: &mut Jobs) -> io::Result<()> {
    let frame = Zeroizing::new(conn.read_frame(STEP).map_err(io::Error::other)?);
    let request: Request = serde_json::from_slice(&frame)
        .map_err(|_| io::Error::other("invalid supervisor request"))?;
    let ready = request.version == VERSION;
    let mut stage = None;
    let state = if ready {
        match request.action {
            Action::Ping => None,
            Action::Create { id, draft } => {
                Some(jobs.enqueue(root, id, Operation::Create { site: id }, Some(draft)))
            }
            Action::Submit { id, operation } => Some(jobs.submit(root, id, operation)),
            Action::Status { id } => Some(jobs.status(id)),
            Action::Track { id } => {
                stage = jobs.stage(id);
                Some(jobs.status(id))
            }
        }
    } else {
        None
    };
    let reply = serde_json::to_vec(&Reply {
        version: VERSION,
        ready,
        state,
        stage,
    })?;
    conn.write_frame(&reply, STEP).map_err(io::Error::other)?;
    // Disconnect discards unread output: allow time for the client to receive and close.
    let _ = conn.read_frame(STEP);
    if ready {
        Ok(())
    } else {
        Err(io::Error::other("incompatible supervisor protocol"))
    }
}

#[cfg(test)]
mod tests;
