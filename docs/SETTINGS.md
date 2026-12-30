# Settings

Open **Settings → General** to change the app’s appearance or the port for new sites.

## Theme

Under **Appearance**, choose **System** to follow Windows, or select **Light** or **Dark**. This changes WepeLocal’s appearance, not your WordPress theme.

## HTTP port

Under **New Sites**, enter an available **HTTP Port** and select **Save**. To restore automatic selection, clear the field and save. WepeLocal tries port `80`, then `8080`, then another available port. Existing site URLs stay the same.

## Data folder

Check **Storage Location** for the active data folder. Select **Tools → Open Data Folder** to open it. The default is `%LOCALAPPDATA%\WepeLocal`.

If you use `--data-root`, point the desktop app and CLI to the same private local folder. Changing the path doesn’t move existing sites.

Moving the app folder also leaves your data in place. Windows ties database administrator credentials to your account and computer. To move a site to another PC, [export the database and back up the files](DATABASE.md#export-the-database) instead of copying the raw MariaDB folder.

[All guides](README.md)
