# Manage sites

In **Sites**, search by name, slug, or URL. Check the address on the site card before making changes.

## Add a site

Select **Add New Site**, enter a name, and check the suggested slug. For example, `travel-tour` gives a new site the hostname `travel-tour.localhost` and the folder `sites\travel-tour\` under the data folder. Select **Continue** to check the actual URL and folder, then [complete WordPress setup](GETTING-STARTED.md#add-a-site). Older sites may still use an IP address or a different folder name.

## Start, open, or stop a site

You can run several sites at once. Start each one from its own card. Stopping one leaves the others running. If your computer slows down, stop sites you aren't using.

- Select **Start**, then **Open Site** to view the site or **WP Admin** to sign in.
- Choose **Open Site Folder** from the site’s menu to find its files.
- Select **Stop** to stop one site or **Tools → Stop All Sites** to stop them all.

If WepeLocal asks what to do when you close the window, **Keep Running** leaves sites running in the background. **Stop All and Exit** stops them first.

## Delete a site

**Deletion permanently removes the site’s database and database account.** WepeLocal archives the site files under `archives` in the data folder. That archive does not contain your database.

1. If you want to keep the site, [export its database](DATABASE.md#export-the-database) and back up its files first.
2. Close the site’s Adminer session with **Tools → Close Adminer** if it’s active.
3. In **Sites**, stop the site and choose **Delete Site** from its menu.
4. Verify the site name, type the exact slug shown in the dialog, and select **Delete Site**.

[All guides](README.md)
