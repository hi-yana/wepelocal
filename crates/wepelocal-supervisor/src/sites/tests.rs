use super::*;
use std::{
    io::{self, Read},
    net::TcpStream,
    path::PathBuf,
    time::Duration,
};
use zeroize::Zeroizing;

fn http(port: u16, route: &str, cookie: &str, body: Option<&str>) -> io::Result<String> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    write!(
        socket,
        "{} {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nCookie: {cookie}\r\n",
        if body.is_some() { "POST" } else { "GET" }
    )?;
    if let Some(body) = body {
        write!(
            socket,
            "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
    } else {
        socket.write_all(b"\r\n")?;
    }
    let mut bytes = Vec::new();
    socket.take(512 * 1024).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn cookie_header<'a>(response: &'a str, cookie: &str) -> Option<&'a str> {
    response
        .split("\r\n")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.eq_ignore_ascii_case("set-cookie")
                && value
                    .trim_start()
                    .split_once('=')
                    .is_some_and(|(key, _)| key == cookie))
            .then(|| value.trim().split(';').next())
            .flatten()
        })
}

fn header<'a>(response: &'a str, key: &str) -> Option<&'a str> {
    response
        .split("\r\n")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case(key).then_some(value.trim())
        })
}

#[test]
fn named_sites_suffix_existing_directory_names_and_reject_reserved_ports()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("wepelocal-names-{}", Uuid::new_v4()));
    crate::database::private_dir::create_private_dir(&root)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let parent = root.join("sites");
        fs::create_dir(&parent)?;
        fs::create_dir(parent.join("Company-Profile"))?;
        fs::create_dir(parent.join("company-profile-2"))?;
        assert_eq!(
            choose_slug(&root, "company-profile", &[]),
            Ok("company-profile-3".into())
        );
        assert_eq!(choose_slug(&root, "lpt1", &[]), Err(Failure::InvalidFields));
        assert_eq!(
            choose_slug(&root, "../outside", &[]),
            Err(Failure::InvalidFields)
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        assert_eq!(check_port(port, None, &[]), Err(Failure::SitePortBusy));
        assert_eq!(
            check_port(port, Some(port), &[]),
            Err(Failure::SitePortBusy)
        );
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
}

#[test]
#[ignore = "requires WEPELOCAL_RUNTIME_FIXTURE with pinned packages"]
fn live_adminer_and_confirmed_scoped_removal() -> Result<(), Box<dyn std::error::Error>> {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let fixture =
        Fixture(std::env::temp_dir().join(format!("wepelocal-stabilize-{}", Uuid::new_v4())));
    let root = &fixture.0;
    let cache = root.join("cache/downloads");
    fs::create_dir_all(&cache)?;
    let source = PathBuf::from(
        std::env::var_os("WEPELOCAL_RUNTIME_FIXTURE")
            .ok_or_else(|| io::Error::other("fixture unavailable"))?,
    );
    let manifest = Manifest::builtin()?;
    for (id, file) in [
        ("apache", "apache-verify/apache.zip"),
        ("php", "apache-verify/php-ts.zip"),
        ("mariadb", "mariadb.zip"),
        ("wp-cli", "wp-cli.phar"),
        ("wordpress", "wordpress.zip"),
        ("adminer", "adminer.php"),
    ] {
        let artifact = manifest.find(id)?;
        let name = artifact
            .url
            .rsplit('/')
            .next()
            .ok_or_else(|| io::Error::other("fixture artifact missing"))?;
        let flat = source.join(name);
        let archive = if flat.is_file() {
            flat
        } else {
            source.join(file)
        };
        fs::copy(archive, cache.join(name))?;
    }
    let mut sites = Sites::default();
    let id = Uuid::new_v4();
    let other = Uuid::new_v4();
    let draft = Draft {
        slug: "remove-test".into(),
        title: "Remove test".into(),
        user: "test".into(),
        email: "test@example.test".into(),
        password: Uuid::new_v4().to_string(),
        allow_download: false,
        expected_http_port: None,
    };
    assert_eq!(sites.create(root, id, draft), Ok(State::Online));
    let store = Store::open(root.clone())?;
    let site = store.site(SiteId(id))?;
    assert_eq!(
        sites.delete(root, id, &site.slug),
        Err(Failure::StopSiteFirst)
    );
    let config = Zeroizing::new(fs::read_to_string(
        site.folder(root)?.join("wp-config.php"),
    )?);
    let password = config
        .lines()
        .find_map(|line| {
            line.strip_prefix("define('DB_PASSWORD', '")?
                .strip_suffix("');")
        })
        .ok_or_else(|| io::Error::other("missing fixture credential"))?;
    let options = store
        .settings()?
        .ok_or_else(|| io::Error::other("missing fixture settings"))?;
    let database = sites
        .database
        .as_ref()
        .ok_or_else(|| io::Error::other("missing live DB"))?;
    database.allocate_site(other)?;
    let port = u16::from(site.port);
    assert_eq!(site.relative_docroot, "sites/remove-test/public");
    assert!(crate::apache::get(port, &site.authority(), "/")?.starts_with("HTTP/1.1 200 "));
    assert!(
        crate::apache::get(port, &site.authority(), "/wp-admin/")?.starts_with("HTTP/1.1 302 ")
    );
    assert!(crate::apache::get(port, "unknown.localhost", "/")?.starts_with("HTTP/1.1 403 "));
    assert!(
        crate::apache::get(port, &site.authority(), "/wp-config.php")?.starts_with("HTTP/1.1 403 ")
    );
    let second = Uuid::new_v4();
    let second_draft = Draft {
        slug: "remove-test".into(),
        title: "Second test site".into(),
        user: "test".into(),
        email: "test@example.test".into(),
        password: Uuid::new_v4().to_string(),
        allow_download: false,
        expected_http_port: None,
    };
    assert_eq!(sites.create(root, second, second_draft), Ok(State::Online));
    let second_site = store.site(SiteId(second))?;
    assert_eq!(second_site.slug, "remove-test-2");
    assert_ne!(site.port, second_site.port);
    assert_eq!(
        sites.database.as_ref().map(SharedDatabase::active_leases),
        Some(2)
    );
    assert_eq!(sites.stop(id), Ok(State::Stopped));
    assert_eq!(sites.inspect(second), Ok(State::Online));
    assert_eq!(sites.start(root, id), Ok(State::Online));
    assert_eq!(sites.stop(id), Ok(State::Stopped));
    assert_eq!(sites.stop(second), Ok(State::Stopped));
    assert!(sites.database.is_none());
    let marker = site.folder(root)?.join(".wepelocal-site");
    fs::write(&marker, second.to_string())?;
    assert_eq!(
        sites.delete(root, id, &site.slug),
        Err(Failure::UnsafeDelete)
    );
    fs::write(marker, id.to_string())?;
    assert_eq!(sites.delete(root, id, "wrong"), Err(Failure::Confirmation));
    assert!(store.site(SiteId(id)).is_ok());
    let State::Tool(tool) = sites
        .open_adminer(root, id)
        .map_err(|err| io::Error::other(format!("Adminer startup: {err:?}")))?
    else {
        return Err(io::Error::other("no tool port").into());
    };
    assert_eq!(
        sites.delete(root, id, &site.slug),
        Err(Failure::StopSiteFirst)
    );
    let login = http(tool, "/", "", None)?;
    let cookie = cookie_header(&login, "adminer_sid")
        .ok_or_else(|| io::Error::other("Adminer session cookie missing"))?;
    let token = login
        .split_once("name='token' value='")
        .and_then(|(_, tail)| tail.split('\'').next())
        .ok_or_else(|| io::Error::other("Adminer login token missing"))?;
    assert!(http(tool, "/?server=example.invalid", cookie, None)?.starts_with("HTTP/1.1 403 "));
    let encoded: String = token.bytes().map(|b| format!("%{b:02X}")).collect();
    let body = Zeroizing::new(format!(
        "token={encoded}&auth[driver]=server&auth[server]=127.0.0.1%3A{}&auth[username]={}&auth[db]={}&auth[password]={password}",
        u16::from(options.db_port),
        site.db_user,
        site.db_name
    ));
    let response = http(tool, "/", cookie, Some(&body))?;
    let location = header(&response, "location").ok_or_else(|| {
        let status = response
            .get(9..12)
            .filter(|code| code.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or("unknown");
        io::Error::other(format!("Adminer login did not redirect (HTTP {status})"))
    })?;
    let local = format!("http://127.0.0.1:{tool}");
    let route = location.strip_prefix(&local).unwrap_or(location);
    assert!(
        route.starts_with("/?") || route.starts_with('?') || route.starts_with("/index.php?"),
        "unexpected Adminer redirect path"
    );
    let route = if route.starts_with('?') {
        format!("/{route}")
    } else {
        route.to_owned()
    };
    let session = cookie_header(&response, "adminer_sid").unwrap_or(cookie);
    let key = cookie_header(&response, "adminer_key")
        .ok_or_else(|| io::Error::other("Adminer encryption cookie missing"))?;
    let page = http(tool, &route, &format!("{session}; {key}"), None)?;
    assert!(
        page.contains("wp_options"),
        "Adminer did not list WordPress tables"
    );
    assert_eq!(sites.close_adminer(), Ok(State::Stopped));
    let acl = PathBuf::from(
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot missing"))?,
    )
    .join("System32/icacls.exe");
    let index = site.folder(root)?.join("public/index.php");
    let set_acl = |args: [&str; 2]| -> io::Result<()> {
        if std::process::Command::new(&acl)
            .arg(&index)
            .args(args)
            .stdout(std::process::Stdio::null())
            .status()?
            .success()
        {
            Ok(())
        } else {
            Err(io::Error::other("could not set isolated fixture ACL"))
        }
    };
    set_acl(["/grant", "*S-1-1-0:(W)"])?;
    assert_eq!(
        sites.delete(root, id, &site.slug),
        Err(Failure::UnsafeDelete)
    );
    assert!(index.is_file());
    assert!(store.site(SiteId(id)).is_ok());
    set_acl(["/remove:g", "*S-1-1-0"])?;
    assert_eq!(sites.delete(root, id, &site.slug), Ok(State::Succeeded));
    assert!(!site.folder(root)?.exists());
    assert!(
        root.join("archives")
            .join(id.to_string())
            .join("public/index.php")
            .is_file()
    );
    assert!(store.site(SiteId(id)).is_err());
    let mut db = SharedDatabase::open(root.clone(), options.db_port.into())?;
    db.acquire()?;
    assert!(
        db.allocate_site(other).is_err(),
        "unrelated database disappeared"
    );
    db.allocate_site(id)?;
    db.release()?;
    Ok(())
}
