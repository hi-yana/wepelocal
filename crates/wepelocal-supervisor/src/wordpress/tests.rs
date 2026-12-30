use super::*;
use crate::database::SharedDatabase;
use std::{
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
};
use uuid::Uuid;

#[test]
#[ignore = "requires WEPELOCAL_RUNTIME_FIXTURE pointing to local verified runtime artifacts"]
fn real_offline_wordpress_install() -> io::Result<()> {
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let source = std::env::var_os("WEPELOCAL_RUNTIME_FIXTURE")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("runtime fixtures missing"))?;
    let temp = Temp(std::env::temp_dir().join(format!("wepelocal-wp-{}", Uuid::new_v4())));
    fs::create_dir(&temp.0)?;
    let root = &temp.0;
    let store = RuntimeStore::new(root.clone()).map_err(io::Error::other)?;
    for (id, file) in [
        ("php", "apache-verify/php-ts.zip"),
        ("mariadb", "mariadb.zip"),
        ("wp-cli", "wp-cli.phar"),
    ] {
        store
            .prepare(id, Some(&source.join(file)))
            .map_err(io::Error::other)?;
    }
    let cache = root.join("cache/downloads");
    fs::create_dir_all(&cache)?;
    fs::copy(
        source.join("wordpress.zip"),
        cache.join("wordpress-7.2.zip"),
    )?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let db_port = listener.local_addr()?.port();
    drop(listener);
    let mut db = SharedDatabase::open(root.clone(), db_port)?;
    db.acquire()?;
    let credentials = db.allocate_site(Uuid::new_v4())?;
    let stage = root.join("new-site");
    let password = random_hex().map_err(io::Error::other)?;
    let fields = || InstallInput {
        title: "WepeLocal test site",
        port: 8080,
        admin_user: "fixture_admin",
        admin_email: "fixture@example.test",
        admin_password: password.as_str(),
    };
    let config = root.join("wp-cli.yml");
    fs::write(&config, b"# Must not load ambient WP-CLI settings.\n")?;
    assert!(install_offline(root, &stage, &credentials, fields()).is_err());
    assert!(!stage.exists());
    fs::remove_file(config)?;
    install_offline(root, &stage, &credentials, fields())?;
    assert!(stage.join("public/wp-admin/index.php").is_file());
    assert!(stage.join("wp-config.php").is_file());
    assert!(!stage.join("public/wp-config.php").exists());
    assert!(!stage.join("public/.htaccess").exists());
    db.release()
}
