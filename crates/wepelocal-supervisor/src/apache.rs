use crate::{
    database::{bootstrap::option_path, private_dir::create_private_dir},
    jobs::Failure,
    ownership::OwnedProcess,
    pipe::security::verify_private_directory,
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use wepelocal_core::{model::Site, runtime::RuntimeStore};
use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};

struct Session(PathBuf);
impl Drop for Session {
    fn drop(&mut self) {
        for name in [
            "httpd.conf",
            "php.ini",
            "httpd.pid",
            "adminer.php",
            "public/index.php",
        ] {
            let _ = fs::remove_file(self.0.join(name));
        }
        if let Ok(entries) = fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("sess_"))
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(self.0.join("public"));
        let _ = fs::remove_dir(&self.0);
    }
}

pub(crate) struct Apache {
    process: OwnedProcess,
    _session: Session,
    port: u16,
    marker: String,
    authority: String,
}

fn path(value: &Path) -> Result<String, Failure> {
    option_path(value)
        .ok()
        .filter(|p| !p.contains(['$', '[', ']', '\'']))
        .ok_or(Failure::UnsafeRuntimeLocation)
}

fn site_folder(root: &Path, site: &Site) -> Result<PathBuf, Failure> {
    let folder = site.folder(root)?;
    site.verify_folder(&folder)?;
    verify_private_directory(&folder).map_err(|_| Failure::UnsafeRuntimeLocation)?;
    Ok(folder)
}

fn new_session(folder: &Path) -> Result<Session, Failure> {
    let session = folder.join(format!("session-{}", Uuid::new_v4()));
    create_private_dir(&session).map_err(|_| Failure::Storage)?;
    Ok(Session(session))
}

impl Apache {
    pub(crate) fn start(
        root: &Path,
        site: &Site,
        fresh: bool,
        progress: &crate::jobs::Progress,
    ) -> Result<Self, Failure> {
        progress.report(crate::jobs::Stage::StartApache);
        let folder = site_folder(root, site)?;
        RuntimeStore::verify_location(&folder.join("public"))?;
        if !folder.join("wp-config.php").is_file() || !folder.join("public/index.php").is_file() {
            return Err(Failure::Storage);
        }
        let session = new_session(&folder)?;
        let server = Self::launch(
            root,
            u16::from(site.port),
            &folder.join("public"),
            session,
            false,
            site.is_named().then(|| site.authority()),
        )?;
        progress.report(crate::jobs::Stage::CheckHttp);
        server.wait_ready("/wp-login.php", "name=\"log\"")?;
        if fresh
            && (!server.check("/", "<html")
                || !server.check("/hello-world/", "<html")
                || !server.check("/wp-json/", "\"namespaces\""))
        {
            return Err(Failure::Http);
        }
        Ok(server)
    }

    pub(crate) fn adminer(root: &Path, site: &Site, db_port: u16) -> Result<Self, Failure> {
        let store = RuntimeStore::new(root.to_owned())?;
        let runtime = store.installed("adminer")?;
        let manifest = wepelocal_core::runtime::Manifest::builtin()?;
        let entry = runtime.join(&manifest.find("adminer")?.entrypoints[0]);
        let folder = site_folder(root, site)?;
        let session = new_session(&folder)?;
        let public = session.0.join("public");
        fs::create_dir(&public).map_err(|_| Failure::Storage)?;
        fs::copy(entry, session.0.join("adminer.php")).map_err(|_| Failure::Storage)?;
        let reservation =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| Failure::SitePortBusy)?;
        let port = reservation
            .local_addr()
            .map_err(|_| Failure::SitePortBusy)?
            .port();
        let script = include_str!("adminer.php")
            .replace("__WL_SITE__", &site.db_name)
            .replace("__WL_DB_PORT__", &db_port.to_string())
            .replace("__WL_HTTP_PORT__", &port.to_string());
        fs::write(public.join("index.php"), script).map_err(|_| Failure::Storage)?;
        drop(reservation);
        let server = Self::launch(root, port, &public, session, true, None)?;
        server.wait_ready("/", "Adminer")?;
        Ok(server)
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    fn launch(
        root: &Path,
        port: u16,
        public: &Path,
        session: Session,
        adminer: bool,
        named_authority: Option<String>,
    ) -> Result<Self, Failure> {
        let reservation =
            TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| Failure::SitePortBusy)?;
        let store = RuntimeStore::new(root.to_owned())?;
        let apache = store.installed("apache")?;
        let php = store.installed("php")?;
        let dir = path(&session.0)?;
        let base = path(&apache)?;
        let code = path(&php)?;
        let public = path(public)?;
        let cookie = if adminer {
            format!(
                "session.name=WepeLocalDb{port}\nsession.cookie_httponly=1\nsession.cookie_samesite=Strict\nmysqli.allow_local_infile=0\n"
            )
        } else {
            String::new()
        };
        let marker = Uuid::new_v4().simple().to_string();
        let ini = format!(
            r#"extension_dir="{code}/ext"
extension=mysqli
extension=mbstring
extension=curl
extension=openssl
extension=fileinfo
extension=gd
extension=intl
extension=zip
extension=exif
memory_limit=128M
max_execution_time=60
post_max_size=64M
upload_max_filesize=48M
max_input_vars=3000
date.timezone=UTC
upload_tmp_dir="{dir}"
session.save_path="{dir}"
display_errors=Off
log_errors=Off
expose_php=Off
{cookie}"#
        );
        let authority = named_authority
            .clone()
            .unwrap_or_else(|| format!("127.0.0.1:{port}"));
        let host_match = if named_authority.is_some() && port == 80 {
            format!(
                "tolower(%{{HTTP_HOST}}) == '{authority}' || tolower(%{{HTTP_HOST}}) == '{authority}:80'"
            )
        } else {
            format!("tolower(%{{HTTP_HOST}}) == '{authority}'")
        };
        let (vhost_start, vhost_end) = if named_authority.is_some() {
            (
                format!(
                    r#"<VirtualHost 127.0.0.1:{port}>
    ServerName unregistered.invalid
    <Location />
        Require all denied
    </Location>
</VirtualHost>
<VirtualHost 127.0.0.1:{port}>
    ServerName {authority}"#
                ),
                "</VirtualHost>",
            )
        } else {
            (String::new(), "")
        };
        let config = format!(
            r#"ServerRoot "{base}"
ServerName 127.0.0.1:{port}
Listen 127.0.0.1:{port}
PidFile "{dir}/httpd.pid"
ErrorLog "NUL"
LogLevel error
ServerTokens Prod
ServerSignature Off
TraceEnable Off
KeepAlive On
KeepAliveTimeout 2
MaxKeepAliveRequests 50
ThreadsPerChild 8
ThreadLimit 8
LoadModule authz_core_module modules/mod_authz_core.so
LoadModule authz_host_module modules/mod_authz_host.so
LoadModule headers_module modules/mod_headers.so
LoadModule dir_module modules/mod_dir.so
LoadModule mime_module modules/mod_mime.so
TypesConfig conf/mime.types
LoadFile "{code}/php8ts.dll"
LoadModule php_module "{code}/php8apache2_4.dll"
PHPIniDir "{dir}"
DirectoryIndex index.php
Header always set X-WepeLocal-Instance "{marker}"
Header always set X-Content-Type-Options "nosniff"
<Directory />
    AllowOverride None
    Options None
    Require all denied
</Directory>
{vhost_start}
DocumentRoot "{public}"
<Directory "{public}">
    AllowOverride None
    Options None
    <RequireAll>
        Require ip 127.0.0.1
        Require expr "{host_match}"
    </RequireAll>
    FallbackResource /index.php
    <FilesMatch "(?i)\.php$">
        SetHandler application/x-httpd-php
    </FilesMatch>
    <FilesMatch "(?i)(^\.|^wp-config|\.(sql|log|ini|env|conf|bak|old|orig|swp|phps|phtml|phar|php[0-9]+)(\.|$)|\.php\.|~$)">
        Require all denied
    </FilesMatch>
</Directory>
<DirectoryMatch "(?i)/wp-content/uploads(/|$)">
    <FilesMatch "(?i)\.(php|phtml|phar)">
        Require all denied
    </FilesMatch>
</DirectoryMatch>
<LocationMatch "(?i)(/\.|/wp-config|/wp-content/uploads/.*\.(php|phtml|phar))">
    Require all denied
</LocationMatch>
{vhost_end}
"#
        );
        fs::write(session.0.join("php.ini"), ini).map_err(|_| Failure::Storage)?;
        let conf = session.0.join("httpd.conf");
        fs::write(&conf, config).map_err(|_| Failure::Storage)?;
        drop(reservation);
        let process = OwnedProcess::spawn_with_runtime(
            &apache.join("bin/httpd.exe"),
            &session.0,
            &["-f".into(), conf.into_os_string()],
            None::<&File>,
            Some(&php),
        )
        .map_err(|_| Failure::Apache)?;
        Ok(Self {
            process,
            _session: session,
            port,
            marker,
            authority,
        })
    }

    fn wait_ready(&self, route: &str, expected: &str) -> Result<(), Failure> {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if !self.alive() {
                return Err(Failure::Apache);
            }
            if self.check(route, expected) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(Failure::Http);
            }
            thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    fn check(&self, route: &str, expected: &str) -> bool {
        let Ok(response) = get(self.port, &self.authority, route) else {
            return false;
        };
        let Some((headers, body)) = response.split_once("\r\n\r\n") else {
            return false;
        };
        headers.starts_with("HTTP/1.1 200 ")
            && headers.contains(&format!("X-WepeLocal-Instance: {}", self.marker))
            && body.contains(expected)
    }

    pub(crate) fn alive(&self) -> bool {
        matches!(self.process.try_wait(), Ok(None))
    }

    pub(crate) fn healthy(&self) -> bool {
        self.alive() && self.check("/wp-login.php", "name=\"log\"")
    }

    pub(crate) fn stop(&self) -> Result<(), Failure> {
        if !self.alive() {
            return Ok(());
        }
        let name: Vec<_> = format!("ap{}_shutdown", self.process.id())
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: Only signal the live mpm_winnt parent's shutdown event; retain its process handle.
        let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(Failure::ForcedStop);
        }
        // SAFETY: OpenEventW returned a new handle with EVENT_MODIFY_STATE.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if unsafe { SetEvent(event.as_raw_handle()) } == 0
            || !matches!(
                self.process.wait_timeout(Duration::from_secs(10)),
                Ok(Some(0))
            )
        {
            return Err(Failure::ForcedStop);
        }
        Ok(())
    }
}

pub(crate) fn get(port: u16, host: &str, route: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_secs(1),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "GET {route} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )?;
    let mut bytes = Vec::new();
    stream.take(2 * 1024 * 1024).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
