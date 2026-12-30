# <img src="assets/branding/icon.svg" width="40" height="34" alt=""> WepeLocal

**Lightweight, portable WordPress development for Windows.**

WepeLocal is a native Windows desktop app for building and testing WordPress sites. Create a site, open it in your browser, and work on themes or plugins without configuring a web server or database by hand.

> **Release status:** `v0.1.0-beta` is in preparation. No public portable ZIP is available yet. The first release is pending license review, end-to-end package testing, and validation on a clean Windows installation.

[Portable setup](#portable-setup) · [Site management](#site-management) · [Build from source](#build-from-source) · [Security](SECURITY.md)

## What you can do

- Run multiple WordPress sites and start or stop each one independently.
- Preview each site's local address and folder before installation. For example, **Company Profile** can use `http://company-profile.localhost` and `sites\company-profile\`.
- Search the site list, open WordPress admin, or jump directly to a site's files.
- Inspect a site's database in Adminer using credentials specific to that site.
- Choose the Windows system theme or switch between light and dark modes.

WepeLocal runs directly on Windows without Docker, WSL, virtual machines, Electron, or a WebView. It requires no WepeLocal account and collects no application telemetry.

## Documentation

The [WepeLocal user guide](docs/README.md) covers installation, site management, database access, settings, and troubleshooting. In the desktop app, select **Support → Read the Docs** to open the guides on GitHub. While the repository is private, you need repository access to view the guides or report a bug.

## System requirements

| Component | Requirement |
| --- | --- |
| Operating system | Windows x64. The oldest supported Windows version has not yet been established. |
| Storage | A private folder on a local drive with enough space for the runtime packages, extracted tools, site files, and databases. |
| Permissions | A standard Windows account. Normal use does not require administrator privileges. |
| Browser | A local web browser for WordPress and Adminer. |
| Network | Internet access for missing packages, online updates, and downloads from plugin or theme directories. |

WepeLocal targets modest hardware, including an Intel Celeron N5100 with 4 GB of RAM. This is a design target, not a verified minimum. Memory use depends on the number of running sites, installed plugins, and browser workload.

## Portable setup

These instructions apply to the Windows x64 beta package once it is available. Rust and Visual Studio are only for developers building from source.

### Download and launch

1. Download `WepeLocal-v0.1.0-beta-windows-x64-portable.zip` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/hi-yana/wepelocal/releases). The **Source code** archives do not contain the Windows application.
2. Open PowerShell in the download folder and check the ZIP's SHA-256 digest:

   ```powershell
   Get-FileHash .\WepeLocal-v0.1.0-beta-windows-x64-portable.zip -Algorithm SHA256
   ```

   Compare the result with `SHA256SUMS.txt`. If the values differ, do not run the package.
3. Extract the entire `WepeLocal` folder to a private local directory. Keep the executables and `resources` folder together.
4. Open `wepelocal.exe`.

The packaging workflow bundles the WordPress stack and app-local Visual C++ runtime files for offline setup. First launch and site creation without a separate redistributable installation still need verification on clean Windows.

### Create your first site

1. Select **Add New Site**. Enter a site name and review the suggested **Site Slug**.
2. Leave **Download missing packages** unchecked for offline setup. If you built from source and have an empty package cache, enable it for the first installation.
3. Select **Continue**. Review the proposed URL and site folder, then enter your WordPress administrator username, password, and email address.
4. Select **Create Site**. When the site is running, choose **Open Site** or **WP Admin**.

## Site management

### Local addresses and ports

New sites use `.localhost` hostnames. Automatic port selection tries `80`, then `8080`, then an available port in the local site range. A non-default port appears in the URL, for example `http://company-profile.localhost:8080`.

Use **Settings → HTTP Port** to specify a port for a new site. This preference does not rewrite existing URLs. Older sites keep their original loopback addresses and folders. WepeLocal does not edit the Windows hosts file.

### Database access

If Adminer is not installed, select **Tools → Install Adminer**. Open the site's menu and select **Open Database**. Use **Copy DB Password** to sign in with the site's database account. Select **Tools → Close Adminer** when finished.

### Storage, backups, and deletion

The desktop app stores sites, databases, settings, and installed runtimes under `%LOCALAPPDATA%\WepeLocal` by default. To use a different private local folder, pass `--data-root` to the desktop app and CLI. Use the same path for both.

Stop all sites and close WepeLocal before moving the application folder. Moving the executables leaves your data in place. Windows DPAPI ties database administrator credentials to your Windows account and computer. To move a site to another computer, back up its files and export its database rather than copying the raw MariaDB directory.

> **Before deleting a site:** Export its database if you need to keep it. WepeLocal archives the site files but permanently removes the database and its account. To confirm deletion, stop the site, close its Adminer session, and enter the exact site slug.

## How WepeLocal works

The Rust desktop app and CLI share a core library. The desktop interface uses Slint with the winit backend and software rendering. An on-demand supervisor handles local requests through a Windows named pipe and manages child processes with Windows Job Objects.

| Component | Role |
| --- | --- |
| Apache HTTP Server and thread-safe PHP | Each running site has its own Apache process tree. PHP runs through `mod_php`, and Apache handles WordPress permalinks without `.htaccess` overrides. |
| MariaDB | Sites under the same data root share a server instance. Each site has a separate database and account. |
| WordPress and WP-CLI | WP-CLI provisions WordPress from the verified local package. |
| Adminer | A separate Apache process serves the database manager for the selected site. |

WepeLocal checks the local cache first. If a package is missing, it looks in `resources/packages` beside the executable. Before installation, it checks the file size and SHA-256 against the [runtime manifest](manifests/runtime-manifest.json), which records the pinned versions and upstream sources.

Local services bind to `127.0.0.1`. WepeLocal is for local development, not production hosting. Plugins and themes run with your Windows account's privileges. Only run code you trust.

## Build from source

Install [Rust via rustup](https://rustup.rs/) and Visual Studio 2022 or Build Tools with **Desktop development with C++**, MSVC v143, and Windows SDK 26100. The [toolchain file](rust-toolchain.toml) pins Rust `1.101.0` and the `x86_64-pc-windows-msvc` target.

Open **Developer PowerShell for VS 2022** configured for x64:

```powershell
git clone https://github.com/hi-yana/wepelocal.git
cd wepelocal
cargo build --workspace --locked
.\spikes\slint-native\target\x86_64-pc-windows-msvc\debug\wepelocal.exe
```

Run Cargo from the repository root. [Cargo configuration](.cargo/config.toml) limits compilation to one job and places the desktop app, supervisor, and CLI in the same output directory. Leave `CARGO_TARGET_DIR` unset to use that path. Once dependencies are cached, add `--offline` to Cargo commands to avoid network access.

### Validation

```powershell
cargo fmt --all -- --check
cargo test -p wepelocal-core --locked
cargo test -p wepelocal-supervisor --locked offline_job_fails_on_empty_cache_and_retains_its_result
```

Use an isolated data root for integration tests. Live runtime tests require matching fixtures and are ignored by default. See the [changelog](CHANGELOG.md) for project history.

### Windows packaging

The [release workflow](.github/workflows/release.yml) builds the locked workspace on a Windows runner, verifies the runtime downloads, collects license notices, and runs a [smoke test](scripts/test-package.ps1) against the extracted ZIP. A successful run produces a portable ZIP and `SHA256SUMS.txt` in the `windows-x64-portable` artifact.

Manual runs do not create a release. A matching version tag can create an unpublished draft only with an approved project license in `LICENSE` and `RELEASE_CLEARANCE` set to `approved`. Maintainers must verify that runner time, cache, and artifact storage will incur no charges before triggering a workflow.

## Contributing and security

For bugs, include your Windows version, WepeLocal version, and steps to reproduce the problem on a disposable site. For feature requests, describe the WordPress task you want to accomplish. See the [contribution guidelines](CONTRIBUTING.md) before submitting changes.

Report vulnerabilities privately following the [security policy](SECURITY.md). Never include credentials, database dumps, or private site files in an issue.

## License

WepeLocal is intended for an open-source release. The project has not yet adopted a license. Third-party components retain their own licenses. See [Third-party notices](THIRD-PARTY-NOTICES.md) for redistribution requirements and outstanding reviews.

---

Created by [Yana Vix](https://yanavix.com/).
