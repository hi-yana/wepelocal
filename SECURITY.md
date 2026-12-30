# Reporting a vulnerability

Do not post vulnerability details in issues or pull requests. Use **Security → Report a vulnerability** on the GitHub repository if available. If that option is absent, request a private reporting channel from the maintainer before sharing details.

Include the affected version, Windows build, expected security boundary and minimal reproduction steps using a disposable site. Remove credentials, local usernames and site content. Do not attach a data root, database dump or `wp-config.php`.

WepeLocal serves development sites on loopback. Plugins and themes execute locally with your Windows account's privileges. Only run code you trust.
