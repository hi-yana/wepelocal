use std::io;

use uuid::Uuid;
use zeroize::Zeroizing;

use super::random_hex;

/// Sensitive connection data; deliberately not serializable or debuggable.
pub struct SiteDatabase {
    identifier: String,
    port: u16,
    password: Zeroizing<String>,
}

impl SiteDatabase {
    pub(super) fn new(id: Uuid, port: u16) -> io::Result<Self> {
        if id.is_nil() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing site id",
            ));
        }

        Ok(Self {
            identifier: format!("wl_{}", id.simple()),
            port,
            password: random_hex().map_err(io::Error::other)?,
        })
    }

    pub fn name(&self) -> &str {
        &self.identifier
    }
    pub fn user(&self) -> &str {
        &self.identifier
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn password(&self) -> &str {
        self.password.as_str()
    }

    pub(super) fn allocation_sql(&self) -> Zeroizing<String> {
        let name = self.name();
        let user = self.user();
        let password = self.password();
        // Database-level grants treat underscores as wildcards unless escaped.
        let grant_name = name.replace('_', "\\_");
        Zeroizing::new(format!(
            "CREATE DATABASE `{name}` CHARACTER SET utf8mb4;\nCREATE USER '{user}'@'127.0.0.1' IDENTIFIED BY '{password}';\nGRANT ALL ON `{grant_name}`.* TO '{user}'@'127.0.0.1';\n"
        ))
    }
}
