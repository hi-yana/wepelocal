# Troubleshooting

## WepeLocal won’t start

Confirm you’re using Windows x64 and launching `wepelocal.exe` from the extracted folder, not inside a ZIP. If files are missing, verify the original download and extract it into a new private folder. Keep your data folder intact. Never download individual DLLs from third-party sites.

## Windows reports a permission error

Use a local folder that other Windows users cannot modify. Avoid shared drives, shortcuts to redirected storage, and folders that require administrator access. Don’t disable security checks or grant access to everyone. If an existing data folder fails validation, keep it intact and ask for help before changing permissions.

## Setup can’t find a package

Connect to the internet and select **Download missing packages** in **Add New Site**. If a package fails verification, don’t run it or bypass the check. Note the package name and error message.

## Site creation stalls at the address check

Use **Back** to change a conflicting slug. If the port is busy, clear **HTTP Port** in [Settings](SETTINGS.md#http-port), save, and retry setup.

## A site won’t start or its HTTP port is busy

Read the error in **Sites**. If another application is using the site's saved port, close it normally only if you recognize it and can safely do so. Retry **Start**. Changing **HTTP Port** in Settings only affects new sites. Don’t stop unfamiliar processes or edit the site's configuration to force a different port.

## WordPress cannot connect to the database

Check whether WepeLocal reports a MariaDB port conflict or a recovery warning. A busy database port is different from the site's HTTP port. If the site can stop normally, stop and restart it once. If recovery is required, stop retrying and report the message. Don’t delete database files, change passwords, or remove recovery markers.

## A site won’t open

Check that the site is running, then select **Open Site**. Use the full address shown in WepeLocal, including any port. Replacing a `.localhost` hostname with `127.0.0.1` can cause WepeLocal to reject the request. You don’t need to edit the Windows hosts file or open firewall ports.

## Sites are missing

Clear the search field. Check **Settings → General → Storage Location** and confirm you’re using the original Windows account and data folder. Don’t recreate the sites or delete recovery files to force a restart.

## Adminer rejects the password

Select **Tools → Close Adminer**, then [reopen Adminer](DATABASE.md#sign-in-to-adminer) and copy the database password from the same site’s menu.

## Report a bug

[GitHub Issues](https://github.com/hi-yana/wepelocal/issues) requires access to the private repository. Include your Windows version, the WepeLocal version from **Settings → About**, steps to reproduce, and what you expected and saw.

Remove private paths and credentials from error messages and screenshots. Don’t attach `wp-config.php`, database exports, site archives, or raw logs.

[All guides](README.md)
