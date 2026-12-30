# Create your first WordPress site

Use a standard Windows x64 account, a private folder on a local drive, and a browser. The first setup requires internet access and the built-in Windows `curl.exe`.

## Download and launch

Download [WepeLocal for Windows x64](https://github.com/hi-yana/wepelocal/releases/download/v0.1.0-beta/WepeLocal-v0.1.0-beta-windows-x64-online.zip) and [SHA256SUMS.txt](https://github.com/hi-yana/wepelocal/releases/download/v0.1.0-beta/SHA256SUMS.txt). [Verify the checksum](../README.md#download-and-launch) before extracting the ZIP. In File Explorer, choose **Extract All** and select a private local folder. Keep `wepelocal.exe`, `wepelocal-supervisor.exe`, and `resources` together.

Only developers need Rust and Visual Studio. If Windows reports missing Visual C++ libraries, install the [Microsoft x64 redistributable](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist). This beta is unsigned. We have not yet tested it on a clean Windows installation.

## Add a site

1. Open `wepelocal.exe` and select **Add New Site**.
2. Enter a **Site Name** and review the suggested **Site Slug**. Use lowercase letters, numbers, and hyphens. For example, `company-profile` gives you the hostname `company-profile.localhost`.
3. Select **Download missing packages**. WepeLocal downloads and verifies Apache, PHP, MariaDB, WordPress and WP-CLI during setup.
4. Select **Continue**. Check **Site URL** and **Site Folder** before proceeding.
5. Enter your WordPress administrator username, password, and email. Save the login in a password manager.
6. Select **Create Site**. Once the site is running, select **Open Site** to view it or **WP Admin** to sign in.

## Work offline

You can create a site offline once WepeLocal has cached all required packages. If a package is missing, reconnect and enable downloads before retrying. Downloading plugins, themes, and online updates also requires a connection.

Install only plugins and themes you trust. Their code runs with your Windows account’s permissions.

[Manage your sites](MANAGING-SITES.md) · [Troubleshooting](TROUBLESHOOTING.md) · [All guides](README.md)
