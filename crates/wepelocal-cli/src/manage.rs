use super::Command;
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
};
use wepelocal_core::{
    errors::{Error, Result},
    model::SiteId,
    storage::Store,
};
use wepelocal_supervisor::{
    client,
    control::{Draft, Operation},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    },
};

struct Console(HANDLE, u32);
impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: Restore the original mode on the same borrowed console handle.
        unsafe {
            SetConsoleMode(self.0, self.1);
        }
    }
}
fn password() -> io::Result<String> {
    let input = io::stdin();
    let _restore = if input.is_terminal() {
        let mut mode = 0;
        // SAFETY: Borrow the process input handle and only change console echo for this read.
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0
            || unsafe { SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT) } == 0
        {
            return Err(io::Error::other("Cannot disable console echo"));
        }
        eprint!("WordPress admin password (12-128 characters): ");
        io::stderr().flush()?;
        Some(Console(handle, mode))
    } else {
        None
    };
    let mut line = String::new();
    input.read_line(&mut line)?;
    if input.is_terminal() {
        eprintln!();
    }
    while line.ends_with(['\r', '\n']) {
        line.pop();
    }
    Ok(line)
}
pub(super) fn execute(root: &Path, command: Command) -> Result<()> {
    let store = Store::open(root.to_owned())?;
    let op = match command {
        Command::Create {
            slug,
            title,
            user,
            email,
            download,
        } => {
            wepelocal_core::model::validate_slug(&slug)?;
            let draft = Draft {
                title: title.unwrap_or_else(|| slug.clone()),
                slug,
                user,
                email,
                password: password()?,
                allow_download: download,
                expected_http_port: None,
            };
            client::connect(root)?;
            let id = client::create(root, draft)?;
            let site = store.site(SiteId(id))?;
            println!(
                "Running: {}\nWordPress admin: {}/wp-admin/",
                site.url(),
                site.url()
            );
            return Ok(());
        }
        Command::StopAll => Operation::StopAll,
        Command::Start { ref slug } | Command::Stop { ref slug } | Command::Status { ref slug } => {
            let item = store
                .list_sites()?
                .into_iter()
                .find(|s| &s.slug == slug)
                .ok_or(Error::NotFound)?;
            let site = item.id.0;
            println!("{}  {}", item.slug, item.url());
            match command {
                Command::Start { .. } => Operation::Start { site },
                Command::Stop { .. } => Operation::Stop { site },
                _ => Operation::Inspect { site },
            }
        }
        _ => return Err(Error::Invalid("unknown site operation")),
    };
    client::connect(root)?;
    println!("{:?}", client::execute(root, op)?);
    Ok(())
}
