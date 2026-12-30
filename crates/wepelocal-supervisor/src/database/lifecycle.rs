use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER,
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::AF_INET,
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
};
use zeroize::Zeroizing;

use super::{
    DatabaseRuntime, SealedAdminCredential,
    bootstrap::{option_path, path_arg},
    private_dir::create_private_dir,
};
use crate::ownership::OwnedProcess;

const START_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

pub struct SharedDatabase {
    root: PathBuf,
    runtime: DatabaseRuntime,
    private: PathBuf,
    _lock: File,
    port: u16,
    leases: u32,
    process: Option<OwnedProcess>,
}

impl SharedDatabase {
    pub fn open(root: PathBuf, port: u16) -> io::Result<Self> {
        if port == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid MariaDB port",
            ));
        }
        let runtime = DatabaseRuntime::discover(root.clone()).map_err(io::Error::other)?;
        let data = root.join("data");
        fs::create_dir_all(&data)?;
        require_directory(&data)?;
        wepelocal_core::runtime::RuntimeStore::verify_location(&data).map_err(io::Error::other)?;
        let lock = data.join("mariadb.lock");
        match fs::symlink_metadata(&lock) {
            Ok(meta)
                if !meta.is_file()
                    || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
            {
                return Err(io::Error::other("unsafe MariaDB lock"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(lock)?;
        let private = data.join("mariadb-private");
        match create_private_dir(&private) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => require_directory(&private)?,
            Err(e) => return Err(e),
        }
        crate::pipe::security::verify_private_directory(&private).map_err(io::Error::other)?;
        Ok(Self {
            root,
            runtime,
            private,
            _lock: lock,
            port,
            leases: 0,
            process: None,
        })
    }

    pub fn acquire(&mut self) -> io::Result<()> {
        self.acquire_inner(false)
    }

    /// Run MariaDB's own crash recovery on a previously initialized database.
    /// Keep the marker until the authenticated shutdown completes.
    pub(crate) fn recover(&mut self) -> io::Result<()> {
        if self.leases != 0 || self.process.is_some() {
            return Err(io::Error::other(
                "MariaDB recovery requires an idle database",
            ));
        }
        self.acquire_inner(true)?;
        self.release()
    }

    fn acquire_inner(&mut self, recover: bool) -> io::Result<()> {
        if self.leases > 0 {
            self.owned_listener()?;
        } else {
            let marker = self.private.join("server-active");
            if self.process.is_some() || (!recover && marker.try_exists()?) {
                return Err(io::Error::other(super::RecoveryRequired));
            }
            let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, self.port))?;
            let version = self
                .runtime
                .root()
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("missing MariaDB runtime version"))?;
            let marker_content = format!("wepelocal-mariadb-v2 {version}\n");
            if recover {
                validate_active_marker(&marker, marker_content.as_bytes())?;
                self.verify_initialized()?;
            } else {
                self.ensure_initialized()?;
            }
            let config = self.write_server_options()?;
            if !recover {
                let mut journal = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&marker)?;
                journal.write_all(marker_content.as_bytes())?;
                journal.sync_all()?;
            }
            drop(probe);
            let launched = OwnedProcess::spawn_private(
                &self.runtime.root().join("bin/mariadbd.exe"),
                &self.private,
                &[path_arg("--defaults-file=", &config.0), "--console".into()],
                None::<&File>,
            );
            let process = match launched {
                Ok(process) => process,
                Err(e) => {
                    if !recover {
                        fs::remove_file(marker)?;
                    }
                    return Err(e);
                }
            };
            self.process = Some(process);
            let ready = self.wait_ready();
            if let Err(e) = ready {
                self.process.take();
                return Err(e);
            }
        }
        self.leases = self
            .leases
            .checked_add(1)
            .ok_or_else(|| io::Error::other("MariaDB lease limit"))?;
        Ok(())
    }

    pub fn release(&mut self) -> io::Result<()> {
        self.leases = self
            .leases
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("no MariaDB lease to release"))?;
        if self.leases == 0 {
            self.stop()?;
        }
        Ok(())
    }

    pub fn active_leases(&self) -> u32 {
        self.leases
    }

    /// The caller must journal the new site's UUID before allocating its database.
    /// Incomplete allocations are preserved for recovery, never overwritten.
    pub fn allocate_site(&self, id: Uuid) -> io::Result<super::SiteDatabase> {
        let site = super::SiteDatabase::new(id, self.port)?;
        self.execute_admin(&site.allocation_sql())?;
        Ok(site)
    }

    pub(crate) fn drop_site(&self, id: Uuid) -> io::Result<()> {
        if id.is_nil() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let name = format!("wl_{}", id.simple());
        self.execute_admin(&format!(
            "DROP USER IF EXISTS '{name}'@'127.0.0.1';\nDROP DATABASE IF EXISTS `{name}`;\n"
        ))
    }

    fn execute_admin(&self, sql: &str) -> io::Result<()> {
        self.owned_listener()?;
        let config = self.client_config()?;
        let (input, mut writer) = io::pipe()?;
        let child = OwnedProcess::spawn_private(
            &self.runtime.root().join("bin/mariadb.exe"),
            &self.private,
            &[
                path_arg("--defaults-file=", &config.0),
                "--batch".into(),
                "--skip-reconnect".into(),
            ],
            Some(&input),
        )?;
        drop(input);
        writer.write_all(sql.as_bytes())?;
        drop(writer);
        success(&child, "scoped MariaDB allocation", STOP_TIMEOUT)
    }

    fn verify_initialized(&self) -> io::Result<()> {
        let data = self.root.join("data/mariadb");
        require_directory(&data).map_err(|_| {
            io::Error::other("incomplete MariaDB bootstrap; existing data preserved")
        })?;
        crate::pipe::security::verify_private_directory(&data).map_err(io::Error::other)?;
        self.credential()?;
        Ok(())
    }

    fn ensure_initialized(&self) -> io::Result<()> {
        let data = self.root.join("data/mariadb");
        let state = self.private.join("admin.dpapi");
        if data.try_exists()? || state.try_exists()? {
            return self.verify_initialized();
        }
        let plan = self
            .runtime
            .plan_offline_bootstrap()
            .map_err(io::Error::other)?;
        let secret = SealedAdminCredential::generate().map_err(io::Error::other)?;
        create_private_dir(&plan.datadir)?;
        run(
            &plan.installer,
            &self.private,
            &plan.installer_args,
            None::<&File>,
            "MariaDB initializes offline",
            START_TIMEOUT,
        )?;
        crate::pipe::security::reset_new_database_directory_acl(&plan.datadir)
            .map_err(io::Error::other)?;
        let config = self.private_file("bootstrap", plan.defaults_content.as_bytes())?;
        let password = secret.password().map_err(io::Error::other)?;
        let password = password.as_str();
        let sql = Zeroizing::new(format!(
            "FLUSH PRIVILEGES;\nALTER USER 'root'@'localhost' IDENTIFIED BY '{password}';\nDROP DATABASE IF EXISTS test;\nDELETE FROM mysql.global_priv WHERE User='' OR (User='root' AND Host<>'localhost');\nDELETE FROM mysql.db WHERE Db='test' OR Db='test\\\\_%';\nFLUSH PRIVILEGES;\n"
        ));
        let (input, mut writer) = io::pipe()?;
        let args = [
            path_arg("--defaults-file=", &config.0),
            "--bootstrap".into(),
            "--skip-networking".into(),
            "--console".into(),
        ];
        let process =
            OwnedProcess::spawn_private(&plan.server, &self.private, &args, Some(&input))?;
        drop(input);
        // This short statement fits in the anonymous pipe buffer, even before the server reads.
        writer.write_all(sql.as_bytes())?;
        drop(writer);
        success(&process, "MariaDB credential bootstrap", START_TIMEOUT)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(state)?;
        file.write_all(secret.sealed_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    fn credential(&self) -> io::Result<SealedAdminCredential> {
        let path = self.private.join("admin.dpapi");
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() > 4096
        {
            return Err(io::Error::other("invalid MariaDB credential state"));
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(4097).read_to_end(&mut bytes)?;
        SealedAdminCredential::from_sealed_bytes(&bytes).map_err(io::Error::other)
    }

    fn write_server_options(&self) -> io::Result<PrivateFile> {
        let base = option_path(self.runtime.root()).map_err(io::Error::other)?;
        let data = option_path(&self.root.join("data/mariadb")).map_err(io::Error::other)?;
        let conf = format!(
            "[mariadbd]\nbasedir=\"{base}\"\ndatadir=\"{data}\"\nbind-address=127.0.0.1\nport={}\ninnodb_buffer_pool_size=64M\nmax_connections=12\ntable_open_cache=128\ntmp_table_size=8M\nmax_heap_table_size=8M\nperformance_schema=OFF\ngeneral_log=OFF\nslow_query_log=OFF\n",
            self.port
        );
        self.private_file("server", conf.as_bytes())
    }

    fn private_file(&self, purpose: &str, bytes: &[u8]) -> io::Result<PrivateFile> {
        let path = self
            .private
            .join(format!("{purpose}-{}.ini", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let owned = PrivateFile(path);
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(owned)
    }

    fn client_config(&self) -> io::Result<PrivateFile> {
        let secret = self.credential()?.password().map_err(io::Error::other)?;
        let secret = secret.as_str();
        let conf = Zeroizing::new(format!(
            "[client]\nprotocol=tcp\nhost=127.0.0.1\nport={}\nuser=root\npassword={secret}\nconnect-timeout=2\n",
            self.port
        ));
        self.private_file("client", conf.as_bytes())
    }

    pub(crate) fn owned_listener(&self) -> io::Result<()> {
        let process = self
            .process
            .as_ref()
            .ok_or_else(|| io::Error::other("MariaDB is not running"))?;
        if process.try_wait()?.is_some() {
            return Err(io::Error::other("owned MariaDB exited"));
        }
        if !listener_matches(process.id(), self.port)? {
            return Err(io::Error::other("MariaDB loopback listener is not owned"));
        }
        Ok(())
    }

    fn wait_ready(&self) -> io::Result<()> {
        let start = Instant::now();
        while start.elapsed() < START_TIMEOUT {
            if self
                .process
                .as_ref()
                .is_some_and(|p| matches!(p.try_wait(), Ok(Some(_))))
            {
                return Err(io::Error::other("MariaDB exited before readiness"));
            }
            if self.owned_listener().is_ok() {
                let config = self.client_config()?;
                return run(
                    &self.runtime.root().join("bin/mariadb.exe"),
                    &self.private,
                    &[
                        path_arg("--defaults-file=", &config.0),
                        "--batch".into(),
                        "--execute=SELECT VERSION()".into(),
                    ],
                    None::<&File>,
                    "authenticated MariaDB readiness",
                    Duration::from_secs(5),
                );
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "MariaDB readiness timed out",
        ))
    }

    fn stop(&mut self) -> io::Result<()> {
        let result = (|| {
            self.owned_listener()?;
            let config = self.client_config()?;
            run(
                &self.runtime.root().join("bin/mariadb-admin.exe"),
                &self.private,
                &[path_arg("--defaults-file=", &config.0), "shutdown".into()],
                None::<&File>,
                "authenticated MariaDB shutdown",
                STOP_TIMEOUT,
            )?;
            if self
                .process
                .as_ref()
                .ok_or_else(|| io::Error::other("MariaDB not owned"))?
                .wait_timeout(STOP_TIMEOUT)?
                != Some(0)
            {
                return Err(io::Error::other("graceful MariaDB exit not confirmed"));
            }
            fs::remove_file(self.private.join("server-active"))?;
            Ok(())
        })();
        self.process.take();
        result.map_err(|e: io::Error| {
            io::Error::other(format!(
                "{e}; owned MariaDB job closed, check recovery before restart"
            ))
        })
    }
}

impl Drop for SharedDatabase {
    fn drop(&mut self) {
        if self.process.is_some() {
            let _ = self.stop();
        }
    }
}

struct PrivateFile(PathBuf);
impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn validate_active_marker(path: &Path, expected: &[u8]) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() != expected.len() as u64
    {
        return Err(io::Error::other("invalid MariaDB recovery marker"));
    }
    let mut content = vec![0; expected.len()];
    File::open(path)?.read_exact(&mut content)?;
    if content != expected {
        return Err(io::Error::other("invalid MariaDB recovery marker"));
    }
    Ok(())
}

fn require_directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        Ok(())
    } else {
        Err(io::Error::other("unsafe MariaDB directory"))
    }
}

fn run(
    exe: &Path,
    cwd: &Path,
    args: &[OsString],
    input: Option<&impl std::os::windows::io::AsRawHandle>,
    label: &str,
    timeout: Duration,
) -> io::Result<()> {
    let child = OwnedProcess::spawn_private(exe, cwd, args, input)?;
    success(&child, label, timeout)
}

fn success(child: &OwnedProcess, label: &str, timeout: Duration) -> io::Result<()> {
    match child.wait_timeout(timeout)? {
        Some(0) => Ok(()),
        Some(code) => Err(io::Error::other(format!("{label} failed (exit {code})"))),
        None => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{label} timed out"),
        )),
    }
}

fn listener_matches(pid: u32, port: u16) -> io::Result<bool> {
    use std::mem::size_of;
    use std::ptr::null_mut;
    let mut bytes = 0;
    // SAFETY: A null buffer queries required bytes, with writable size storage.
    let mut code = unsafe {
        GetExtendedTcpTable(
            null_mut(),
            &mut bytes,
            0,
            u32::from(AF_INET),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    for _ in 0..3 {
        if code != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        if !(4..=4 * 1024 * 1024).contains(&bytes) {
            return Err(io::Error::other("unexpected TCP table size"));
        }
        let mut table = vec![0_u32; (bytes as usize).div_ceil(4)];
        // SAFETY: The aligned buffer has at least the number of bytes supplied to Windows.
        code = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &mut bytes,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if code != 0 {
            continue;
        }
        let len = table[0] as usize;
        let capacity = (table.len() * 4 - 4) / size_of::<MIB_TCPROW_OWNER_PID>();
        if len > capacity {
            return Err(io::Error::other("invalid TCP table length"));
        }
        // SAFETY: The Windows IPv4 table stores C rows immediately after its DWORD count.
        let rows = unsafe {
            std::slice::from_raw_parts(table.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), len)
        };
        let mut found = false;
        for row in rows.iter().filter(|r| r.dwOwningPid == pid) {
            if row.dwLocalAddr.to_ne_bytes() != [127, 0, 0, 1]
                || u16::from_be(row.dwLocalPort as u16) != port
            {
                return Ok(false);
            }
            found = true;
        }
        return Ok(found);
    }
    Err(io::Error::other("TCP ownership query did not settle"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WEPELOCAL_MARIADB_FIXTURE_ZIP pointing to the pinned local archive"]
    fn live_database_bootstrap_leases_collision_and_restart() -> io::Result<()> {
        let archive = PathBuf::from(
            std::env::var_os("WEPELOCAL_MARIADB_FIXTURE_ZIP")
                .ok_or_else(|| io::Error::other("fixture archive missing"))?,
        );
        let root = std::env::temp_dir().join(format!("wepelocal-db-test-{}", Uuid::new_v4()));
        fs::create_dir(&root)?;
        let cleanup = TestRoot(root.clone());
        wepelocal_core::runtime::RuntimeStore::new(root.clone())
            .and_then(|s| s.prepare("mariadb", Some(&archive)))
            .map_err(io::Error::other)?;
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = other.local_addr()?.port();
        let mut db = SharedDatabase::open(root.clone(), port)?;
        assert!(SharedDatabase::open(root.clone(), port).is_err());
        assert!(db.acquire().is_err());
        assert!(other.local_addr().is_ok());
        assert!(!root.join("data/mariadb").exists());
        drop(other);
        db.acquire()?;
        db.acquire()?;
        assert_eq!(db.active_leases(), 2);
        let site_id = Uuid::new_v4();
        let site = db.allocate_site(site_id)?;
        assert!(db.allocate_site(site_id).is_err());
        let other = db.allocate_site(Uuid::new_v4())?;
        let lookalike = site.name().replace('_', "x");
        db.execute_admin(&format!("CREATE DATABASE `{lookalike}`;"))?;
        let defaults = Zeroizing::new(format!(
            "[client]\nprotocol=tcp\nhost=127.0.0.1\nport={}\nuser={}\npassword={}\n",
            site.port(),
            site.user(),
            site.password(),
        ));
        let client = db.private_file("test-site", defaults.as_bytes())?;
        let query = |name: &str| -> io::Result<_> {
            OwnedProcess::spawn_private(
                &db.runtime.root().join("bin/mariadb.exe"),
                &db.private,
                &[
                    path_arg("--defaults-file=", &client.0),
                    format!("--execute=CREATE TABLE `{name}`.fixture (id INT)").into(),
                ],
                None::<&File>,
            )?
            .wait_timeout(STOP_TIMEOUT)
        };
        assert_eq!(query(site.name())?, Some(0));
        assert!(matches!(query(other.name())?, Some(code) if code != 0));
        assert!(matches!(query(&lookalike)?, Some(code) if code != 0));
        db.release()?;
        db.owned_listener()?;
        db.release()?;
        assert!(db.process.is_none());
        drop(db);
        let mut reopened = SharedDatabase::open(root, port)?;
        reopened.acquire()?;
        reopened.release()?;
        assert!(!reopened.private.join("server-active").exists());
        reopened.acquire()?;
        // Closing this test fixture's job simulates abrupt supervisor exit.
        drop(reopened.process.take());
        drop(reopened);
        let mut reopened = SharedDatabase::open(cleanup.0.clone(), port)?;
        assert!(
            reopened
                .acquire()
                .unwrap_err()
                .to_string()
                .contains("E_DB_RECOVERY_REQUIRED")
        );
        assert!(reopened.private.join("server-active").exists());
        assert!(reopened.process.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other("owned fixture listener did not close"));
            }
            thread::sleep(Duration::from_millis(50));
        }
        reopened.recover()?;
        assert!(!reopened.private.join("server-active").exists());
        reopened.acquire()?;
        reopened.release()?;
        Ok(())
    }

    struct TestRoot(PathBuf);
    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
