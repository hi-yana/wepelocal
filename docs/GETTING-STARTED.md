# Create your first WordPress site

No public portable ZIP is available yet. If you have repository access, see [Build from source](../README.md#build-from-source). GitHub’s source archives don’t include the Windows app.

Use a standard Windows x64 account, a private folder on a local drive, and a browser. You’ll need internet access if any required packages are missing.

## Download and launch

Once the beta is available, download the Windows x64 portable ZIP and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/hi-yana/wepelocal/releases). [Verify the checksum](../README.md#download-and-launch) before extracting the ZIP. In File Explorer, choose **Extract All** and select a private local folder. Keep `wepelocal.exe`, `wepelocal-supervisor.exe`, and `resources` together.

Rust and Visual Studio are for building from source. The portable package is designed to supply PHP, Apache, and MariaDB without separate installations. Testing on clean Windows is still pending.

## Add a site

1. Open `wepelocal.exe` and select **Add New Site**.
2. Enter a **Site Name** and review the suggested **Site Slug**. Use lowercase letters, numbers, and hyphens. For example, `company-profile` gives you the hostname `company-profile.localhost`.
3. Select **Download missing packages** if you need WepeLocal to fetch packages. Leave it unchecked for offline setup.
4. Select **Continue**. Check **Site URL** and **Site Folder** before proceeding.
5. Enter your WordPress administrator username, password, and email. Save the login in a password manager.
6. Select **Create Site**. Once the site is running, select **Open Site** to view it or **WP Admin** to sign in.

## Work offline

You can create a site offline when the required verified packages are bundled or cached. If a package is missing, reconnect and enable downloads before retrying. Downloading plugins, themes, and online updates also requires a connection.

Install only plugins and themes you trust. Their code runs with your Windows account’s permissions.

[Manage your sites](MANAGING-SITES.md) · [Troubleshooting](TROUBLESHOOTING.md) · [All guides](README.md)
