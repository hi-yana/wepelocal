use std::{fmt, net::Ipv4Addr, path::Path};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::{Error, Result};

pub const SCHEMA_VERSION: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SiteId(pub Uuid);

impl fmt::Display for SiteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Port(u16);

impl TryFrom<u16> for Port {
    type Error = Error;
    fn try_from(value: u16) -> Result<Self> {
        if value == 0 {
            return Err(Error::Invalid("port must be nonzero"));
        }
        Ok(Self(value))
    }
}

impl From<Port> for u16 {
    fn from(port: Port) -> Self {
        port.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RuntimeVersion(String);

impl TryFrom<String> for RuntimeVersion {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        let parts: Vec<_> = value.split('.').collect();
        if !(2..=3).contains(&parts.len())
            || parts.iter().any(|part| {
                part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return Err(Error::Invalid("invalid runtime version"));
        }
        Ok(Self(value))
    }
}

impl From<RuntimeVersion> for String {
    fn from(version: RuntimeVersion) -> Self {
        version.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    Ask,
    StopAll,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub schema_version: u64,
    pub root_id: Uuid,
    pub theme_mode: ThemeMode,
    pub locale: String,
    pub default_php: RuntimeVersion,
    pub preferred_port_range: [Port; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_port: Option<Port>,
    pub editor_path: Option<String>,
    pub db_version: RuntimeVersion,
    pub db_port: Port,
    pub close_behavior: CloseBehavior,
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Schema(self.schema_version));
        }
        let [start, end] = self.preferred_port_range;
        if self.root_id.is_nil()
            || start.0 > end.0
            || (start.0..=end.0).contains(&self.db_port.0)
            || self.http_port == Some(self.db_port)
        {
            return Err(Error::Invalid("invalid data root or port range"));
        }
        if self.locale.is_empty()
            || self.locale.len() > 16
            || (self
                .editor_path
                .as_ref()
                .is_some_and(|p| !Path::new(p).is_absolute()))
        {
            return Err(Error::Invalid("invalid locale or editor path"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub schema_version: u64,
    pub id: SiteId,
    pub slug: String,
    pub display_name: String,
    pub wp_version: Option<RuntimeVersion>,
    pub php_version: RuntimeVersion,
    pub host: Ipv4Addr,
    pub port: Port,
    pub relative_docroot: String,
    pub db_name: String,
    pub db_user: String,
    pub secret_ref: Uuid,
    pub created_at: String,
    pub debug_enabled: bool,
}

impl Site {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Schema(self.schema_version));
        }
        validate_slug(&self.slug)?;
        let legacy = format!("sites/{}/public", self.id);
        let named = format!("sites/{}/public", self.slug);
        if self.id.0.is_nil()
            || self.secret_ref.is_nil()
            || self.host != Ipv4Addr::LOCALHOST
            || (self.relative_docroot != legacy
                && (self.relative_docroot != named || is_uuid_label(&self.slug)))
        {
            return Err(Error::Invalid(
                "invalid site identity, host or managed path",
            ));
        }
        let expected_db_name = format!("wl_{}", self.id.0.simple());
        if self.db_name != expected_db_name || self.db_user != expected_db_name {
            return Err(Error::Invalid(
                "database identifiers must match the site identity",
            ));
        }
        if self.display_name.trim().is_empty()
            || self.display_name.len() > 256
            || self.display_name.chars().any(char::is_control)
            || self.created_at.is_empty()
        {
            return Err(Error::Invalid("invalid site metadata"));
        }
        Ok(())
    }

    pub fn is_named(&self) -> bool {
        !is_uuid_label(&self.slug) && self.relative_docroot == format!("sites/{}/public", self.slug)
    }

    pub fn folder(&self, root: &Path) -> Result<std::path::PathBuf> {
        self.validate()?;
        let folder = if self.is_named() {
            self.slug.clone()
        } else {
            self.id.to_string()
        };
        Ok(root.join("sites").join(folder))
    }

    #[cfg(windows)]
    pub fn verify_folder(&self, folder: &Path) -> Result<()> {
        use std::io::Read;
        self.validate()?;
        crate::runtime::RuntimeStore::verify_location(folder)?;
        if self.is_named() {
            let marker = folder.join(".wepelocal-site");
            crate::runtime::RuntimeStore::verify_location(&marker)?;
            let mut identity = String::new();
            std::fs::File::open(marker)?
                .take(64)
                .read_to_string(&mut identity)?;
            if identity != self.id.to_string() {
                return Err(Error::Invalid("site directory identity mismatch"));
            }
        }
        Ok(())
    }

    pub fn authority(&self) -> String {
        if self.is_named() {
            named_authority(&self.slug, self.port.0)
        } else {
            format!("{}:{}", self.host, self.port.0)
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.authority())
    }
}

pub fn named_authority(slug: &str, port: u16) -> String {
    if port == 80 {
        format!("{slug}.localhost")
    } else {
        format!("{slug}.localhost:{port}")
    }
}

pub fn suggest_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(char::from(byte.to_ascii_lowercase()));
            separator = false;
            if slug.len() >= 48 {
                slug.truncate(48);
                break;
            }
        } else {
            separator = true;
        }
    }
    let slug = slug.trim_end_matches('-');
    if validate_slug(slug).is_ok() && !is_uuid_label(slug) {
        slug.to_owned()
    } else if slug.is_empty() {
        "site".to_owned()
    } else {
        format!(
            "{}-site",
            slug.chars()
                .take(43)
                .collect::<String>()
                .trim_end_matches('-')
        )
    }
}

pub fn is_uuid_label(slug: &str) -> bool {
    Uuid::parse_str(slug).is_ok()
}

pub fn validate_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 48
        || slug.starts_with('-')
        || slug.ends_with('-')
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::Invalid("invalid site slug"));
    }
    if matches!(slug, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            slug.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
    {
        return Err(Error::Invalid("reserved Windows site slug"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_windows_slug() {
        for slug in ["hello-world", "site2"] {
            assert!(validate_slug(slug).is_ok());
        }
        for slug in [
            "../wp", "con", "lpt9", "com1", "Site", "a:b", "-site", "a.", "a ",
        ] {
            assert!(validate_slug(slug).is_err(), "{slug}");
        }
    }
    #[test]
    fn named_sites_preserve_the_legacy_layout() -> crate::errors::Result<()> {
        let id = SiteId(Uuid::new_v4());
        let mut site = Site {
            schema_version: SCHEMA_VERSION,
            id,
            slug: "company-profile".into(),
            display_name: "Company Profile".into(),
            wp_version: None,
            php_version: "8.4.29".to_owned().try_into()?,
            host: Ipv4Addr::LOCALHOST,
            port: 8000.try_into()?,
            relative_docroot: format!("sites/{id}/public"),
            db_name: format!("wl_{}", id.0.simple()),
            db_user: format!("wl_{}", id.0.simple()),
            secret_ref: id.0,
            created_at: "1".into(),
            debug_enabled: false,
        };
        let root = Path::new("root");
        assert_eq!(site.folder(root)?, root.join("sites").join(id.to_string()));
        assert_eq!(site.url(), "http://127.0.0.1:8000");
        site.relative_docroot = "sites/company-profile/public".into();
        site.port = 80.try_into()?;
        site.display_name = "Renamed Company".into();
        assert_eq!(site.folder(root)?, root.join("sites/company-profile"));
        assert_eq!(site.url(), "http://company-profile.localhost");
        site.port = 8080.try_into()?;
        assert_eq!(site.url(), "http://company-profile.localhost:8080");
        site.relative_docroot = "sites/../public".into();
        assert!(site.folder(root).is_err());
        assert_eq!(suggest_slug("Travel & Tour"), "travel-tour");
        assert_eq!(suggest_slug("CON"), "con-site");
        assert_eq!(suggest_slug("!!!"), "site");
        assert_eq!(suggest_slug(&id.to_string()), format!("{id}-site"));
        Ok(())
    }

    #[test]
    fn rejects_invalid_port_and_version() {
        assert!(Port::try_from(0).is_err());
        assert!(serde_json::from_str::<Port>("0").is_err());
        assert!(RuntimeVersion::try_from("8.4.29".to_owned()).is_ok());
        assert!(RuntimeVersion::try_from("8.4.29/../../php".to_owned()).is_err());
    }
}
