# WepeLocal third-party notices

For a fresh staging folder containing all six pinned downloads in `resources/packages`, run `scripts/collect-licenses.ps1 -Stage <absolute-stage-folder>` with Windows PowerShell 5.1 or PowerShell 7. Cargo's locked dependencies must already be cached. The collector verifies package sizes and SHA-256 digests against `manifests/runtime-manifest.json` before reading notices. It never runs packaged code.

Ship `licenses/` intact. Its `index.json` maps components to numbered text files. The Windows Cargo graph includes build-time and potentially unused dependencies. ZIP filename matching can miss embedded notices. Review every flagged entry and reconcile the inventory with the actual distribution. License identifiers alone do not grant clearance.

## WepeLocal and Slint

WepeLocal uses Slint 1.19.1 under its `GPL-3.0-only` option. WepeLocal itself is licensed under GNU GPL version 3 only. Include the license text and applicable notices with each distribution. For binary releases, provide the complete corresponding source for that build, including the required dependency sources and build scripts, in accordance with GPLv3 section 6. The project license does not relicense separately distributed runtime components.

## Supplemental notices

- `manifests/licenses/rust.json` maps exact crate versions to upstream license texts at the revisions recorded in the crates. The collector uses them when a published crate lacks a license file.
- [WP-CLI 3.0.1](https://github.com/wp-cli/wp-cli/blob/v3.0.1/LICENSE) uses the MIT license. The dependency notice file identifies the upstream revisions from the PHAR's Composer metadata.
- Adminer 6.3.4, copyright 2007 Jakub Vrana, is included under the Apache License 2.0 option in its [license declaration](https://github.com/vrana/adminer/blob/v6.3.4/LICENSE). The package includes the [Apache license text](https://www.apache.org/licenses/LICENSE-2.0.txt).

## Release blockers
- **Microsoft CRT:** The MariaDB ZIP includes `msvcp140*` and `vcruntime140*` DLLs. The [Visual Studio 2022 REDIST list](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution) permits eligible licensees to distribute unmodified retail CRT files under the applicable terms. Verify the publisher's rights for the specific files supplied by the runner and MariaDB. A Microsoft signature alone does not establish permission. If unresolved, withhold the affected bundle. Direct users to Microsoft's official x64 redistributable for prerequisites; do not copy system DLLs.
- **MariaDB 11.4.14 (GPL-2.0-only) and WordPress 7.2 (GPL-2.0-or-later):** Preserve notices and license texts. For binary distribution provide complete corresponding source, including applicable patches and build scripts, or another compliant source arrangement under the chosen GPL version. An upstream URL alone is not a source plan. Verify bundled plugins, themes, fonts and libraries separately. Keep independent programs separate; review any linking across GPLv2-only and GPLv3-only boundaries.
- **Apache HTTP Server 2.4.72 (Apache-2.0) and PHP 8.4.29 (PHP-3.01):** Preserve Apache LICENSE and NOTICE, PHP terms and redistribution notes. Check Apache Lounge and bundled library terms. Include the PHP acknowledgment: “This product includes PHP software, freely available from <http://www.php.net/software/>”.
- **WP-CLI bundle:** Reconcile the notices with all embedded code, including Composer's generated loader. The pinned versions of `nb/oxymel` and `wp-cli/site-health-command` declare MIT in Composer metadata but lack a standalone license file. Confirm their notices before distribution.
