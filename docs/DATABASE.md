# Access a site’s database

Sites in the same data folder share a MariaDB server. Each site has its own database and account. Adminer uses the site’s database password, which is separate from your WordPress login.

## Sign in to Adminer

1. If Adminer is missing, select **Tools → Install Adminer**. You may need internet access.
2. In **Sites**, open the site’s menu and choose **Open Database**.
3. From the same site’s menu, select **Copy DB Password**. Paste it into the Adminer password field in your browser and sign in.
4. Clear the clipboard and remove the password from clipboard history if enabled.

## Inspect tables

Check the site name before opening its database. In Adminer, select a table to inspect its structure or browse rows. Changes apply to the local site immediately. Export the database before editing or removing records.

## Export the database

In Adminer, select **Export** for the site’s database. Include the structure and data for all tables, choose SQL output, and save the file in a private folder outside the site. Check that the export contains your tables and data before deleting the site.

For a full site backup, also copy the site files using **Open Site Folder**. The SQL export doesn’t include uploads, plugins, or themes.

WepeLocal does not offer a one-click restore. Keep the original export and site files together. Do not overwrite a working database to test an export.

When finished, select **Tools → Close Adminer** in WepeLocal. Closing the browser tab alone doesn’t stop Adminer.

[Manage sites](MANAGING-SITES.md) · [All guides](README.md)
