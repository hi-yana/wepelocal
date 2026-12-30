use slint::{CloseRequestResponse, ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    ffi::OsStr,
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc::{self, SyncSender},
    thread,
};
use wepelocal_core::{
    model::{
        Port, Site, SiteId, ThemeMode, is_uuid_label, named_authority, suggest_slug, validate_slug,
    },
    runtime::{Manifest, RuntimeStore},
    storage::Store,
};
use wepelocal_supervisor::{
    client,
    control::{Draft, Operation, State},
};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

slint::slint! {
    #[edition = "1.19"]
    #[include_path = "src"]
    #[include_path = "crates/wepelocal-desktop/src"]
    export { App, SiteRow } from "app.slint";
}

enum Work {
    Refresh,
    Preview(String),
    SetHttpPort(Option<Port>),
    Create(Draft),
    Action(String, String),
    Appearance(ThemeMode),
    Delete(String, String),
    Exit,
}
enum Reply {
    BrowserOpened,
    Snapshot(Snapshot),
    Preview { slug: String, port: u16 },
}

struct Snapshot {
    http_port: Option<Port>,
    rows: Vec<(Site, State)>,
    theme: ThemeMode,
    created: Option<String>,
    exit: bool,
    tool: bool,
    notice: &'static str,
    deleted: bool,
}
fn open(target: &OsStr) -> io::Result<()> {
    let name: Vec<_> = target.encode_wide().chain([0]).collect();
    // SAFETY: The caller supplies a verified folder, a loopback URL, or a fixed HTTPS URL.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            name.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(io::Error::other(
            "Windows could not open the requested location.",
        ));
    }
    Ok(())
}
fn data_root() -> io::Result<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next(), args.next()) {
        (Some(flag), Some(root), None) if flag == "--data-root" => std::path::absolute(root),
        (None, None, None) => std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("WepeLocal"))
            .ok_or_else(|| io::Error::other("Local app data is unavailable.")),
        _ => Err(io::Error::other("Expected --data-root PATH")),
    }
}
fn stage_message(stage: wepelocal_supervisor::control::Stage) -> &'static str {
    use wepelocal_supervisor::control::{Runtime, Stage};
    match stage {
        Stage::Preparing(runtime) => match runtime {
            Runtime::Apache => "Preparing Apache...",
            Runtime::Php => "Preparing PHP...",
            Runtime::WpCli => "Preparing WP-CLI...",
            Runtime::WordPress => "Checking the WordPress package...",
            Runtime::Mariadb => "Preparing MariaDB...",
            Runtime::Adminer => "Preparing Adminer...",
        },
        Stage::Database => "Connecting to MariaDB...",
        Stage::Allocate => "Creating the site database...",
        Stage::Extract => "Preparing WordPress files...",
        Stage::Install => "Installing WordPress...",
        Stage::Permalinks => "Configuring permalinks and privacy...",
        Stage::VerifyInstall => "Verifying WordPress installation...",
        Stage::StartApache => "Starting Apache and PHP...",
        Stage::CheckHttp => "Checking WordPress over HTTP...",
        Stage::Commit => "Saving the site...",
        Stage::StopApache => "Stopping Apache...",
        Stage::StopDatabase => "Shutting down MariaDB...",
        Stage::ArchiveSite => "Archiving site files...",
        Stage::RemoveDatabase => "Removing the site database and user...",
    }
}

fn process(root: &Path, work: Work, update: impl Fn(&'static str)) -> io::Result<Reply> {
    if let Work::Action(action, _) = &work {
        let url = match action.as_str() {
            "docs" => Some("https://github.com/hi-yana/wepelocal/tree/main/docs"),
            "issues" => Some("https://github.com/hi-yana/wepelocal/issues"),
            "donate" => Some("https://saweria.co/yanavix"),
            _ => None,
        };
        if let Some(url) = url {
            open(OsStr::new(url))?;
            return Ok(Reply::BrowserOpened);
        }
    }
    if let Work::Preview(slug) = &work {
        let (slug, port) = wepelocal_supervisor::preview_site(root, slug)
            .map_err(|error| io::Error::other(format!("WepeLocal: {error:?}")))?;
        return Ok(Reply::Preview { slug, port });
    }
    let progress = |stage| update(stage_message(stage));
    let store = Store::open(root.to_owned()).map_err(io::Error::other)?;
    let mut created = None;
    let mut exit = false;
    let mut deleted = false;
    let mut notice = "";
    let mut items = store.list_sites().map_err(io::Error::other)?;
    if !matches!(&work, Work::Action(action, _) if action == "attribution")
        && (!items.is_empty() || !matches!(work, Work::Refresh))
    {
        client::connect(root)?;
    }
    match work {
        Work::Refresh => {}
        Work::Preview(_) => return Err(io::Error::other("Preview was not processed.")),
        Work::SetHttpPort(port) => {
            client::execute(root, Operation::SetHttpPort { port })?;
            notice = "HTTP port preference saved for new sites.";
        }
        Work::Exit => {
            client::execute_with_progress(root, Operation::StopAll, progress)?;
            exit = true;
        }
        Work::Create(draft) => {
            let id = client::create_with_progress(root, draft, progress)?;
            items = store.list_sites().map_err(io::Error::other)?;
            created = Some(store.site(SiteId(id)).map_err(io::Error::other)?.slug);
            notice = "Site created. Open it in your browser or go to WP Admin.";
        }
        Work::Delete(slug, confirmation) => {
            let item = items
                .iter()
                .find(|item| item.slug == slug)
                .ok_or_else(|| io::Error::other("Site not found. Refresh the list."))?;
            client::execute_with_progress(
                root,
                Operation::Delete {
                    site: item.id.0,
                    confirmation,
                },
                progress,
            )?;
            items = store.list_sites().map_err(io::Error::other)?;
            deleted = true;
            notice = "Site removed. Its files were kept in the archives folder. The database was deleted.";
        }
        Work::Appearance(mode) => {
            client::execute(root, Operation::Theme { mode })?;
        }
        Work::Action(action, _) if action == "attribution" => {
            open(OsStr::new("https://yanavix.com/"))?;
        }
        Work::Action(action, _) if action == "folder" => {
            RuntimeStore::verify_location(root).map_err(io::Error::other)?;
            open(root.as_os_str())?;
        }
        Work::Action(action, _) if action == "install-adminer" => {
            client::execute(
                root,
                Operation::PrepareRuntime {
                    runtime: wepelocal_supervisor::control::Runtime::Adminer,
                    allow_download: true,
                },
            )?;
            notice = "Adminer is ready. Choose Open Database from a site's menu.";
        }
        Work::Action(action, _) if action == "close-adminer" => {
            client::execute_with_progress(root, Operation::CloseAdminer, progress)?;
            notice = "Adminer closed.";
        }
        Work::Action(action, _) if action == "stop-all" => {
            client::execute_with_progress(root, Operation::StopAll, progress)?;
        }
        Work::Action(action, slug) => {
            let item = items
                .iter()
                .find(|site| site.slug == slug)
                .ok_or_else(|| io::Error::other("Site not found. Refresh the list."))?;
            let site = item.id.0;
            match action.as_str() {
                "site-folder" => {
                    let path = item.folder(root).map_err(io::Error::other)?;
                    item.verify_folder(&path).map_err(io::Error::other)?;
                    if !path.is_dir() {
                        return Err(io::Error::other("The managed site folder is unavailable."));
                    }
                    open(path.as_os_str())?;
                }
                "open" | "admin" => {
                    if client::execute(root, Operation::Inspect { site })? != State::Online {
                        return Err(io::Error::other("Start the site before opening it."));
                    }
                    let suffix = if action == "admin" { "/wp-admin/" } else { "/" };
                    open(OsStr::new(&format!("{}{suffix}", item.url())))?;
                }
                "adminer" => {
                    let outcome = client::execute_with_progress(
                        root,
                        Operation::Adminer { site },
                        progress,
                    )
                    .map_err(|error| {
                        if error.to_string() == "WepeLocal: RuntimeMissing" {
                            io::Error::other(
                                "Adminer is missing. Open Tools and select Install Adminer.",
                            )
                        } else {
                            error
                        }
                    })?;
                    let State::Tool(port) = outcome else {
                        return Err(io::Error::other("Adminer did not start."));
                    };
                    open(OsStr::new(&format!("http://127.0.0.1:{port}/")))?;
                    notice = "Adminer opened. Use Copy DB Password and paste it into the browser. Clear the clipboard afterward.";
                }
                "db-password" => {
                    crate::clipboard::copy_password(root, item)?;
                    notice = "Site database password copied. Clear the clipboard after use.";
                }
                "start" => {
                    client::execute_with_progress(root, Operation::Start { site }, progress)?;
                }
                "stop" => {
                    client::execute_with_progress(root, Operation::Stop { site }, progress)?;
                }
                _ => return Err(io::Error::other("Unknown site action.")),
            }
        }
    }
    if !items.is_empty() && !exit {
        update("Refreshing site status...");
    }
    let tool = !items.is_empty()
        && matches!(
            client::execute(root, Operation::AdminerStatus),
            Ok(State::Tool(_))
        );
    let settings = store.settings().map_err(io::Error::other)?;
    let theme = settings
        .as_ref()
        .map_or(ThemeMode::System, |value| value.theme_mode);
    let http_port = settings.and_then(|value| value.http_port);
    let rows = items
        .into_iter()
        .map(|site| {
            let state = client::execute(root, Operation::Inspect { site: site.id.0 })
                .unwrap_or(State::Unknown);
            (site, state)
        })
        .collect();
    Ok(Reply::Snapshot(Snapshot {
        http_port,
        rows,
        theme,
        created,
        exit,
        tool,
        notice,
        deleted,
    }))
}
fn filter(ui: &App, items: &[SiteRow]) {
    let query = ui.get_query().trim().to_lowercase();
    let rows = items
        .iter()
        .filter(|row| {
            row.title.to_lowercase().contains(&query)
                || row.slug.contains(&query)
                || row.url.contains(&query)
        })
        .cloned()
        .collect::<Vec<_>>();
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
}
fn display(ui: &App, snapshot: Snapshot, items: &mut Vec<SiteRow>) {
    ui.set_appearance(match snapshot.theme {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    });
    let previously_selected = ui.get_selected_site().slug;
    let selected_slug = snapshot
        .created
        .as_deref()
        .unwrap_or(previously_selected.as_str());
    if snapshot.deleted {
        ui.set_dialog(0);
        ui.set_confirmation("".into());
    }
    ui.set_message(snapshot.notice.into());
    ui.set_success(snapshot.deleted || snapshot.created.is_some());
    ui.set_has_tool(snapshot.tool);
    ui.set_loaded(true);
    ui.set_port_setting(
        snapshot
            .http_port
            .map_or_else(String::new, |port| u16::from(port).to_string())
            .into(),
    );
    if snapshot.created.is_some() {
        ui.set_page(0);
        ui.set_step(0);
        ui.set_preview_port(0);
        ui.set_query("".into());
        ui.set_site_title("".into());
        ui.set_slug("".into());
        ui.set_username("".into());
        ui.set_email("".into());
        ui.set_download(false);
    }
    let running = snapshot
        .rows
        .iter()
        .filter(|(_, state)| *state == State::Online)
        .count();
    let stopped = snapshot
        .rows
        .iter()
        .filter(|(_, state)| *state == State::Stopped)
        .count();
    ui.set_has_active(snapshot.tool || stopped < snapshot.rows.len());
    ui.set_summary(
        format!(
            "{} {} · {running} running · {stopped} stopped",
            snapshot.rows.len(),
            if snapshot.rows.len() == 1 {
                "site"
            } else {
                "sites"
            }
        )
        .into(),
    );
    items.clear();
    for (site, state) in snapshot.rows {
        let url = site.url();
        items.push(SiteRow {
            slug: site.slug.into(),
            title: site.display_name.into(),
            url: url.into(),
            version: site
                .wp_version
                .map_or_else(|| "Not recorded".into(), |v| String::from(v).into()),
            php: String::from(site.php_version).into(),
            online: state == State::Online,
            status: match state {
                State::Online => "Running",
                State::Stopped => "Stopped",
                _ => "Unknown",
            }
            .into(),
        });
    }
    let selected = items.iter().find(|row| row.slug.as_str() == selected_slug);
    if let Some(row) = selected {
        ui.set_selected_site(row.clone());
        if snapshot.created.is_some() {
            ui.set_show_detail(true);
        }
    } else {
        ui.set_selected_site(SiteRow::default());
        ui.set_show_detail(false);
    }
    filter(ui, items);
    if snapshot.exit {
        let _ = slint::quit_event_loop();
    }
}
fn send(ui: &App, tx: &SyncSender<Work>, work: Work, message: &str) {
    if ui.get_busy() {
        return;
    }
    ui.set_error(false);
    ui.set_success(false);
    if tx.try_send(work).is_err() {
        ui.set_message("The worker is unavailable. Reopen WepeLocal.".into());
        ui.set_error(true);
        return;
    }
    ui.set_busy(true);
    ui.set_message(message.into());
}
fn explain(error: io::Error) -> String {
    let reason = error.to_string();
    match reason.as_str() {
        "WepeLocal: RuntimeMissing" => "A package is missing. Allow downloads or supply the verified local cache.",
        "WepeLocal: Integrity" => "A package failed verification. Check the cache before retrying.",
        "WepeLocal: InvalidFields" => "Check the username, email and password. Use a local admin account.",
        "WepeLocal: DuplicateSite" => "That site name is no longer available. Check availability again.",
        "WepeLocal: SitePortBusy" => "The HTTP port is unavailable or reserved by another site. Check availability again or change the port in Settings.",
        "WepeLocal: DatabasePortBusy" => "The MariaDB port is in use. Stop the conflicting service yourself or use a new data folder.",
        "WepeLocal: DatabaseRecoveryRequired" => "MariaDB did not stop normally. Keep the data folder intact for recovery.",
        "WepeLocal: UnsafeRuntimeLocation" => "Use a private local data folder that other Windows accounts cannot modify.",
        "WepeLocal: StopSiteFirst" => "Stop this site and close its Adminer session before deleting it.",
        "WepeLocal: Confirmation" => "Type the exact site slug to confirm deletion.",
        "WepeLocal: UnsafeDelete" => "Deletion refused: the managed paths could not be verified. No files were removed.",
        "WepeLocal: Http" => "WordPress did not pass the HTTP check. Refresh the site list before retrying.",
        _ => &reason,
    }.to_owned()
}

fn read_draft(ui: &App) -> Draft {
    Draft {
        slug: ui.get_slug().trim().into(),
        title: ui.get_site_title().trim().into(),
        user: ui.get_username().trim().into(),
        email: ui.get_email().trim().into(),
        password: ui.get_password().to_string(),
        allow_download: ui.get_download(),
        expected_http_port: None,
    }
}

fn clear_validation(ui: &App) {
    ui.set_title_error("".into());
    ui.set_slug_error("".into());
    ui.set_username_error("".into());
    ui.set_email_error("".into());
    ui.set_password_error("".into());
}

fn validate_step(ui: &App, step: i32, draft: &Draft) -> bool {
    clear_validation(ui);
    match step {
        0 => {
            let title_ok = !draft.title.is_empty()
                && draft.title.len() <= 256
                && !draft.title.chars().any(char::is_control);
            if !title_ok {
                ui.set_title_error(
                    "Enter a site name of up to 256 bytes without control characters.".into(),
                );
            }
            let slug_error = if validate_slug(&draft.slug).is_err() || is_uuid_label(&draft.slug) {
                "Use 1 to 48 lowercase letters, digits, or hyphens. Avoid reserved Windows names and UUIDs."
            } else {
                ""
            };
            ui.set_slug_error(slug_error.into());
            title_ok && slug_error.is_empty()
        }
        2 => {
            let user_ok = !draft.user.is_empty()
                && draft.user.len() <= 60
                && draft
                    .user
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
            let email_ok = draft.email.len() <= 128
                && draft.email.split_once('@').is_some_and(|(name, domain)| {
                    !name.is_empty() && domain.contains('.') && !domain.contains('@')
                })
                && draft.email.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'@' | b'-' | b'_' | b'.' | b'+')
                });
            let password_ok = (12..=128).contains(&draft.password.len())
                && draft.password.trim() == draft.password
                && !draft.password.chars().any(char::is_control);
            if !user_ok {
                ui.set_username_error(
                    "Use 1 to 60 letters, digits, periods, hyphens, or underscores.".into(),
                );
            }
            if !email_ok {
                ui.set_email_error("Enter a valid admin email address (up to 128 bytes).".into());
            }
            if !password_ok {
                ui.set_password_error(
                    "Use 12 to 128 bytes with no leading or trailing spaces or control characters."
                        .into(),
                );
            }
            user_ok && email_ok && password_ok
        }
        _ => true,
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let ui = App::new()?;
    let root = data_root()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    ui.set_folder(root.to_string_lossy().as_ref().into());
    let manifest = Manifest::builtin()?;
    let versions = |id: &str| manifest.find(id).map(|v| String::from(v.version.clone()));
    ui.set_wordpress_version(versions("wordpress")?.into());
    ui.set_php_version(versions("php")?.into());
    ui.set_database_version(versions("mariadb")?.into());
    ui.set_apache_version(versions("apache")?.into());
    ui.on_suggest_slug(|name| suggest_slug(name.as_str()).into());
    let weak = ui.as_weak();
    ui.on_clear_validation(move || {
        if let Some(ui) = weak.upgrade() {
            clear_validation(&ui);
        }
    });
    let (tx, rx) = mpsc::sync_channel::<Work>(1);
    let rows = Rc::new(RefCell::new(Vec::<SiteRow>::new()));
    let items = Rc::clone(&rows);
    let weak = ui.as_weak();
    ui.on_filter(move |_| {
        if let Some(ui) = weak.upgrade() {
            filter(&ui, &items.borrow());
        }
    });
    let current = Rc::clone(&rows);
    let weak = ui.as_weak();
    ui.on_validate_step(move |step| {
        weak.upgrade()
            .is_some_and(|ui| validate_step(&ui, step, &read_draft(&ui)))
    });
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_preview_site(move || {
        if let Some(ui) = weak.upgrade().filter(|ui| !ui.get_busy()) {
            ui.set_preview_port(0);
            send(
                &ui,
                &sender,
                Work::Preview(ui.get_slug().trim().into()),
                "Checking the site address and folder...",
            );
        }
    });
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_save_http_port(move |text| {
        if let Some(ui) = weak.upgrade().filter(|ui| !ui.get_busy()) {
            let port = if text.trim().is_empty() {
                None
            } else if let Some(port) = text
                .trim()
                .parse::<u16>()
                .ok()
                .and_then(|value| Port::try_from(value).ok())
            {
                Some(port)
            } else {
                ui.set_error(true);
                ui.set_success(false);
                ui.set_message(
                    "Enter a port from 1 to 65535, or leave it blank for automatic selection."
                        .into(),
                );
                return;
            };
            send(
                &ui,
                &sender,
                Work::SetHttpPort(port),
                "Saving HTTP port preference...",
            );
        }
    });
    let (events, receive) = mpsc::sync_channel(1);
    let callback = ui.as_weak();
    ui.on_result_ready(move || {
        if let Some(ui) = callback.upgrade()
            && let Ok(result) = receive.try_recv()
        {
            ui.set_busy(false);
            ui.set_pending_slug("".into());
            ui.set_pending_action("".into());
            ui.set_error(false);
            ui.set_message("".into());
            match result {
                Ok(Reply::BrowserOpened) => {}
                Ok(Reply::Snapshot(snapshot)) => display(&ui, snapshot, &mut current.borrow_mut()),
                Ok(Reply::Preview { slug, port }) => {
                    ui.set_preview_url(format!("http://{}", named_authority(&slug, port)).into());
                    ui.set_preview_slug(slug.into());
                    ui.set_preview_port(i32::from(port));
                }
                Err(err) => {
                    ui.set_error(true);
                    ui.set_message(explain(err).into());
                }
            }
        }
    });
    let weak = ui.as_weak();
    let worker = thread::Builder::new()
        .name("desktop-client".into())
        .spawn(move || {
            while let Ok(work) = rx.recv() {
                let result = process(&root, work, |message| {
                    let _ = weak.upgrade_in_event_loop(move |ui| ui.set_message(message.into()));
                });
                if events.send(result).is_err()
                    || weak
                        .upgrade_in_event_loop(|ui| ui.invoke_result_ready())
                        .is_err()
                {
                    break;
                }
            }
        })?;
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_perform(move |action, slug| {
        if let Some(ui) = weak.upgrade() {
            let message = match action.as_str() {
                "start" => "Starting WordPress...",
                "stop" | "stop-all" => "Stopping sites...",
                "refresh" => "Checking sites...",
                "install-adminer" => "Preparing Adminer from its verified source...",
                "adminer" => "Opening Adminer...",
                "close-adminer" => "Closing Adminer...",
                _ => "Opening...",
            };
            ui.set_pending_slug(slug.clone());
            ui.set_pending_action(action.clone());
            let work = if action == "refresh" {
                Work::Refresh
            } else {
                Work::Action(action.to_string(), slug.to_string())
            };
            send(&ui, &sender, work, message);
        }
    });
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_theme(move |index| {
        if let Some(ui) = weak.upgrade() {
            let mode = match index {
                1 => ThemeMode::Light,
                2 => ThemeMode::Dark,
                _ => ThemeMode::System,
            };
            send(&ui, &sender, Work::Appearance(mode), "Saving appearance...");
        }
    });
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_delete_site(move |slug, confirmation| {
        if let Some(ui) = weak.upgrade() {
            send(
                &ui,
                &sender,
                Work::Delete(slug.to_string(), confirmation.to_string()),
                "Removing the site...",
            );
        }
    });
    let weak = ui.as_weak();
    let sender = tx.clone();
    ui.on_create_site(move || {
        if let Some(ui) = weak.upgrade().filter(|ui| !ui.get_busy()) {
            let mut draft = read_draft(&ui);
            let Ok(port) = u16::try_from(ui.get_preview_port()) else {
                return;
            };
            if port == 0 {
                return;
            }
            for step in [0, 2] {
                if !validate_step(&ui, step, &draft) {
                    ui.set_step(step);
                    return;
                }
            }
            draft.slug = ui.get_preview_slug().to_string();
            draft.expected_http_port = Some(port);
            ui.set_preview_port(0);
            send(
                &ui,
                &sender,
                Work::Create(draft),
                "Preparing your WordPress site...",
            );
            if ui.get_busy() {
                ui.set_password("".into());
            }
        }
    });
    let weak = ui.as_weak();
    let sender = tx.clone();
    ui.on_close_app(move |stop| {
        if let Some(ui) = weak.upgrade() {
            if stop {
                send(&ui, &sender, Work::Exit, "Stopping sites and MariaDB...");
            } else {
                let _ = slint::quit_event_loop();
            }
        }
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            if ui.get_busy() {
                return CloseRequestResponse::KeepWindowShown;
            }
            if ui.get_has_active() || ui.get_error() {
                ui.set_dialog(2);
                return CloseRequestResponse::KeepWindowShown;
            }
        }
        CloseRequestResponse::HideWindow
    });
    tx.send(Work::Refresh)
        .map_err(|_| io::Error::other("Cannot load sites"))?;
    let outcome = ui.run();
    drop(ui);
    drop(tx);
    worker
        .join()
        .map_err(|_| io::Error::other("Desktop worker failed"))?;
    Ok(outcome?)
}
