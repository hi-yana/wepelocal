Create local WordPress sites on Windows x64 and run them side by side. Each site has a `.localhost` address, its own database and a separate database account. Open WordPress admin or use Adminer to inspect a site's database.

## Installation

Use a standard Windows account, a private local folder and a browser. Download the portable ZIP and `SHA256SUMS.txt`. Compare the ZIP's SHA-256 with the published value, extract the entire folder and launch `wepelocal.exe`. Choose **Add New Site** to set up WordPress from the bundled packages.

## Limitations

- Sites are local to this computer. Each running site starts its own Apache process tree. The sites share MariaDB.
- Moving the application does not move your sites. Back up site files and export databases before changing computers.
- Test on a disposable site before using the beta for project work. The 4 GB RAM target is not a guaranteed memory budget.

Report reproducible bugs in [Issues](https://github.com/hi-yana/wepelocal/issues). Remove private data from reports. For vulnerabilities, follow the repository's security policy.

## Licensing

WepeLocal is licensed under the GNU General Public License, version 3 only (GPL-3.0-only). See `LICENSE` for the terms. The package includes a third-party license inventory under `licenses/`.

Created by [Yana Vix](https://yanavix.com/).
