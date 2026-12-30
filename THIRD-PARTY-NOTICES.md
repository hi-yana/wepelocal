# WepeLocal third-party notices

For a fresh staging folder containing all six pinned downloads in `resources/packages`, run `scripts/collect-licenses.ps1 -Stage <absolute-stage-folder>` with Windows PowerShell 5.1 or PowerShell 7. Cargo's locked dependencies must already be cached. The collector verifies package sizes and SHA-256 digests against `manifests/runtime-manifest.json` before reading notices. It never runs packaged code.

Ship `licenses/` intact. Its `index.json` maps components to numbered text files. The Windows Cargo graph includes build-time and potentially unused dependencies. ZIP filename matching can miss embedded notices. Review every flagged entry and reconcile the inventory with the actual distribution. License identifiers alone do not grant clearance.

## WepeLocal and Slint

WepeLocal uses Slint 1.19.1 under its `GPL-3.0-only` option. WepeLocal itself is licensed under GNU GPL version 3 only. Include the license text and applicable notices with each distribution. For binary releases, provide the complete corresponding source for that build, including the required dependency sources and build scripts, in accordance with GPLv3 section 6. The project license does not relicense separately distributed runtime components.

## Release blockers
- **Microsoft CRT:** The MariaDB ZIP includes `msvcp140*` and `vcruntime140*` DLLs. Verify redistribution rights for these and any other Microsoft files against the applicable Visual Studio terms and REDIST list. If unresolved, withhold the affected bundle. Direct users to Microsoft's official x64 redistributable for prerequisites; do not copy system DLLs.
- **MariaDB 11.4.14 (GPL-2.0-only) and WordPress 7.2 (GPL-2.0-or-later):** Preserve notices and license texts. For binary distribution provide complete corresponding source, including applicable patches and build scripts, or another compliant source arrangement under the chosen GPL version. An upstream URL alone is not a source plan. Verify bundled plugins, themes, fonts and libraries separately. Keep independent programs separate; review any linking across GPLv2-only and GPLv3-only boundaries.
- **Apache HTTP Server 2.4.72 (Apache-2.0) and PHP 8.4.29 (PHP-3.01):** Preserve Apache LICENSE and NOTICE, PHP terms and redistribution notes. Check Apache Lounge and bundled library terms. Include the PHP acknowledgment: “This product includes PHP software, freely available from <http://www.php.net/software/>”.
- **WP-CLI 3.0.1 (MIT) and Adminer 6.3.4 (Apache-2.0 OR GPL-2.0-only):** Obtain exact upstream copyright and license texts, including PHAR dependencies. Document the Adminer option chosen. The collector verifies these files but does not extract PHP or PHAR content.
