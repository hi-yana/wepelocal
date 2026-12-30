//! Offline WordPress installation into an unpublished site directory.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    time::Duration,
};

use wepelocal_core::runtime::{Manifest, RuntimeCache, RuntimeStore};
use zeroize::Zeroizing;

use crate::{
    database::{SiteDatabase, bootstrap::option_path, private_dir::create_private_dir, random_hex},
    jobs::{Progress, Stage},
    ownership::OwnedProcess,
};

pub struct InstallInput<'a> {
    pub title: &'a str,
    pub port: u16,
    pub admin_user: &'a str,
    pub admin_email: &'a str,
    pub admin_password: &'a str,
}

/// `stage` must be an unused child of a trusted directory under the runtime root.
/// A failed install leaves the private stage intact; the transaction owns cleanup.
pub fn install_offline(
    root: &Path,
    stage: &Path,
    db: &SiteDatabase,
    input: InstallInput<'_>,
) -> io::Result<()> {
    install_with_progress(root, stage, db, input, None, &Progress::default())
}

pub(crate) fn install_with_progress(
    root: &Path,
    stage: &Path,
    db: &SiteDatabase,
    input: InstallInput<'_>,
    named_slug: Option<&str>,
    progress: &Progress,
) -> io::Result<()> {
    validate(&input)?;
    let named_url = named_slug
        .map(|slug| {
            wepelocal_core::model::validate_slug(slug).map_err(io::Error::other)?;
            Ok::<_, io::Error>(format!(
                "http://{}",
                wepelocal_core::model::named_authority(slug, input.port)
            ))
        })
        .transpose()?;
    let site_url = named_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", input.port));
    progress.report(Stage::Extract);
    let parent = stage
        .parent()
        .filter(|path| path.starts_with(root))
        .ok_or_else(|| io::Error::other("invalid WordPress staging path"))?;
    RuntimeStore::verify_location(parent).map_err(io::Error::other)?;
    // WP-CLI searches ancestors for project config, which can load arbitrary PHP.
    for ancestor in parent.ancestors().filter(|path| path.has_root()) {
        for config in ["wp-cli.yml", "wp-cli.local.yml"] {
            match fs::symlink_metadata(ancestor.join(config)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
                Ok(_) => return Err(io::Error::other("unexpected WP-CLI project configuration")),
            }
        }
    }
    let store = RuntimeStore::new(root.to_owned()).map_err(io::Error::other)?;
    let php = store.installed("php").map_err(io::Error::other)?;
    let cli = store.installed("wp-cli").map_err(io::Error::other)?;
    let manifest = Manifest::builtin().map_err(io::Error::other)?;
    let cli = cli.join(
        &manifest
            .find("wp-cli")
            .map_err(io::Error::other)?
            .entrypoints[0],
    );
    let artifact = manifest.find("wordpress").map_err(io::Error::other)?;
    let archive = RuntimeCache::new(root)
        .and_then(|cache| cache.cached("wordpress"))
        .map_err(io::Error::other)?;
    let ext = option_path(&php.join("ext")).map_err(io::Error::other)?;
    option_path(stage).map_err(io::Error::other)?;
    create_private_dir(stage)?;
    let extracted = artifact
        .stage_zip(&archive, stage)
        .map_err(io::Error::other)?;
    let docroot = stage.join("public");
    let source = extracted.root().join(
        artifact
            .archive_root
            .as_deref()
            .ok_or_else(|| io::Error::other("missing WordPress archive root"))?,
    );
    fs::rename(source, &docroot)?;
    let ini = stage.join("install-php.ini");
    write_new(&ini, format!("extension_dir=\"{ext}\"\nextension=mysqli\nextension=mbstring\ndisplay_errors=Off\nlog_errors=Off\nmemory_limit=128M\n").as_bytes())?;
    let config = wp_config(db)?;
    write_new(&stage.join("wp-config.php"), config.as_bytes())?;
    let wp = WpCli {
        php: &php.join("php.exe"),
        cli: &cli,
        ini: &ini,
        stage,
        docroot: &docroot,
    };
    let url = format!("--url={site_url}");
    let title = format!("--title={}", input.title);
    let user = format!("--admin_user={}", input.admin_user);
    let email = format!("--admin_email={}", input.admin_email);
    progress.report(Stage::Install);
    wp.run(
        &[
            "core",
            "install",
            &url,
            &title,
            &user,
            &email,
            "--skip-email",
            "--prompt=admin_password",
        ],
        Some(input.admin_password),
        "install",
    )?;
    progress.report(Stage::Permalinks);
    wp.run(
        &["option", "update", "permalink_structure", "/%postname%/"],
        None,
        "permalink option",
    )?;
    wp.run(&["rewrite", "flush"], None, "rewrite flush")?;
    wp.run(
        &["option", "update", "blog_public", "0"],
        None,
        "privacy option",
    )?;
    progress.report(Stage::VerifyInstall);
    wp.run(&["core", "is-installed"], None, "verify installation")?;
    if let Some(url) = named_url {
        let constants = format!("define('WP_HOME', '{url}');\ndefine('WP_SITEURL', '{url}');\n");
        let mut config = config;
        config.insert_str("<?php\n".len(), &constants);
        let replacement = stage.join("wp-config.php.new");
        write_new(&replacement, config.as_bytes())?;
        fs::rename(replacement, stage.join("wp-config.php"))?;
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub(crate) fn validate(input: &InstallInput<'_>) -> io::Result<()> {
    let user = input.admin_user;
    let email = input.admin_email;
    let password = input.admin_password;
    if input.port == 0
        || input.title.trim().is_empty()
        || input.title.len() > 256
        || input.title.chars().any(char::is_control)
        || user.is_empty()
        || user.len() > 60
        || !user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || email.len() > 128
        || !email.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && domain.contains('.') && !domain.contains('@')
        })
        || !email.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'@' | b'-' | b'_' | b'.' | b'+')
        })
        || !(12..=128).contains(&password.len())
        || password.trim() != password
        || password.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid WordPress install fields",
        ));
    }
    Ok(())
}

fn wp_config(db: &SiteDatabase) -> io::Result<Zeroizing<String>> {
    use std::fmt::Write as _;
    // Database identifiers and passwords are internally generated lowercase hex (plus a fixed prefix).
    let mut config = Zeroizing::new(format!(
        "<?php\ndefine('DB_NAME', '{}');\ndefine('DB_USER', '{}');\ndefine('DB_PASSWORD', '{}');\ndefine('DB_HOST', '127.0.0.1:{}');\ndefine('DB_CHARSET', 'utf8mb4');\ndefine('DB_COLLATE', '');\n",
        db.name(),
        db.user(),
        db.password(),
        db.port()
    ));
    for key in [
        "AUTH_KEY",
        "SECURE_AUTH_KEY",
        "LOGGED_IN_KEY",
        "NONCE_KEY",
        "AUTH_SALT",
        "SECURE_AUTH_SALT",
        "LOGGED_IN_SALT",
        "NONCE_SALT",
    ] {
        let salt = random_hex().map_err(io::Error::other)?;
        writeln!(&mut *config, "define('{key}', '{}');", salt.as_str())
            .map_err(io::Error::other)?;
    }
    config.push_str("$table_prefix = 'wp_';\ndefine('WP_ENVIRONMENT_TYPE', 'local');\ndefine('WP_DEBUG', false);\ndefine('WP_DEBUG_DISPLAY', false);\ndefine('DISALLOW_FILE_EDIT', true);\nif (!defined('ABSPATH')) { define('ABSPATH', __DIR__ . '/public/'); }\nrequire_once ABSPATH . 'wp-settings.php';\n");
    Ok(config)
}

struct WpCli<'a> {
    php: &'a Path,
    cli: &'a Path,
    ini: &'a Path,
    stage: &'a Path,
    docroot: &'a Path,
}

impl WpCli<'_> {
    fn run(&self, command: &[&str], password: Option<&str>, step: &'static str) -> io::Result<()> {
        let mut path = OsString::from("--path=");
        path.push(self.docroot);
        let mut args = vec![
            "-c".into(),
            self.ini.into(),
            self.cli.into(),
            path,
            "--skip-plugins".into(),
            "--skip-themes".into(),
            "--skip-packages".into(),
        ];
        args.extend(command.iter().map(OsString::from));
        // WP-CLI can echo prompted arguments. Neither stream is inherited or persisted.
        let child = if let Some(password) = password {
            let (read, mut write) = io::pipe()?;
            let child = OwnedProcess::spawn_private(self.php, self.stage, &args, Some(&read))?;
            drop(read);
            write.write_all(password.as_bytes())?;
            write.write_all(b"\n")?;
            child
        } else {
            OwnedProcess::spawn_private(self.php, self.stage, &args, None::<&File>)?
        };
        match child.wait_timeout(Duration::from_secs(60))? {
            Some(0) => Ok(()),
            Some(code) => Err(io::Error::other(format!(
                "WordPress {step} failed ({code})"
            ))),
            None => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("WordPress {step} timed out"),
            )),
        }
    }
}

#[cfg(test)]
mod tests;
