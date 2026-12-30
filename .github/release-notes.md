## Download for Windows x64

Choose **WepeLocal-v0.1.0-beta-windows-x64-online.zip** under Assets. The other ZIPs contain source code, not the application.

1. Compare the ZIP's SHA-256 with `SHA256SUMS.txt` and extract the entire folder to a private local directory.
2. Run `wepelocal.exe`. Select **Add New Site**, name your site and enable **Download missing packages**.
3. Choose **Continue**, review the address and enter the WordPress administrator details. Select **Create Site**, then **WP Admin**.

The first setup downloads and verifies Apache, PHP, MariaDB, WordPress and WP-CLI. Once cached, these packages can be reused offline. For database access, choose **Tools → Install Adminer**. Sites run locally and can be started and stopped independently.

## Beta requirements and limitations

- Use Windows x64 with the built-in `curl.exe`, an internet connection for first setup and a browser. If Visual C++ runtime libraries are missing, use the [official Microsoft x64 redistributable](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist). Never download individual DLLs.
- This is an unsigned beta. Compatibility with clean Windows installations is not yet confirmed. Use disposable sites and keep backups. Files and databases stay in `%LOCALAPPDATA%\WepeLocal` when moving the app.
- [User guide](https://github.com/hi-yana/wepelocal/tree/main/docs) · [Report a bug](https://github.com/hi-yana/wepelocal/issues). Remove private information before posting.

## Source and licensing

WepeLocal is licensed under GPL-3.0-only. The source archives for this tag contain the application and build scripts. The `rust-sources.zip` asset contains the matching Rust dependency sources in `.crate` format. Runtime downloads come directly from their respective distributors and retain their own terms.

Created by [Yana Vix](https://yanavix.com/).
