# WepeLocal engineering rules

## Produk dan batas perubahan
- WepeLocal (`wepelocal.exe`) adalah aplikasi desktop native Windows x64 untuk WordPress, gratis dan ditujukan untuk open source. Fokus sekarang: stabilisasi, kompatibilitas WordPress, dan perangkat Intel Celeron N5100/RAM 4 GB. Jangan membangun ulang produk.
- Portable ZIP tanpa installer atau admin untuk alur normal. Data root privat default `%LOCALAPPDATA%\WepeLocal`; `--data-root` menerima folder lokal dengan ACL aman. Jangan ubah lokasi atau migrasikan data diam-diam. Kredensial DPAPI terikat ke akun dan mesin; jangan menjanjikan pemindahan datadir mentah lintas mesin.
- Pertahankan Rust, Slint native (winit/software), Apache Portable + PHP TS/mod_php, MariaDB Portable, WP-CLI dan Adminer. Tidak ada Docker, WSL, VM, Electron, Tauri, WebView, layanan Windows, server LAN, akun WepeLocal, telemetry, iklan, atau cloud wajib.
- Jangan mengubah arsitektur, teknologi, konfigurasi build, atau fitur stabil di luar scope tanpa persetujuan. Hindari refactoring besar dan dependensi tanpa kebutuhan teknis. Jangan commit, push, atau publikasi tanpa instruksi.

## Kebijakan biaya permanen (Rp0)
- Pengembangan, build, pengujian, hosting, distribusi, dan penggunaan WepeLocal harus bebas biaya untuk pengembang dan pengguna. Jangan gunakan layanan, API, infrastruktur, atau lisensi yang mewajibkan pembayaran. Jangan aktifkan billing, tambahkan metode pembayaran, atau gunakan trial yang beralih ke paket berbayar.
- Pertahankan GitHub Free. Sebelum menjalankan atau memicu GitHub Actions (termasuk lewat push, pull request, atau tag), pastikan runner, penyimpanan artifact, cache, dan penggunaan lain tidak dapat menimbulkan tagihan. Periksa ketentuan terkini, kuota yang tersisa, dan batas pengeluaran yang berlaku. Jangan menganggap semua penggunaan gratis hanya karena repository public.
- Jika biaya tidak bisa dipastikan Rp0, kuota gratis habis, atau ketentuan berubah, hentikan operasi terkait dan cari alternatif gratis. Jangan beralih ke layanan berbayar atau menjalankan release build dan packaging di laptop sebagai pengganti.

## Arsitektur dan direktori
- `crates/wepelocal-core`: model, penyimpanan, manifest, cache dan instalasi runtime terverifikasi. Core tidak bergantung pada Slint.
- `crates/wepelocal-supervisor`: supervisor Windows on-demand; IPC named pipe per data root; proses milik aplikasi dalam Job Objects. Satu Apache tree per situs aktif, satu MariaDB per root dengan lease, Adminer memakai Apache terpisah.
- `crates/wepelocal-cli` dan `crates/wepelocal-desktop`: klien CLI dan Slint berbagi core dan supervisor. I/O dan proses di worker, bukan UI thread. Jangan tahan IPC saat operasi panjang; laporkan tahap nyata.
- `manifests/` memuat pin runtime dan provenance; `assets/branding/` memuat SVG resmi. `spikes/` berisi eksperimen; Slint spike bukan member workspace utama.
- Di data root, `runtime/`, `cache/`, `config/`, `data/`, `sites/` dan `archives/` adalah data lokal. Bukan isi Git atau ZIP distribusi. Situs baru memakai `sites/<slug>/` dengan marker UUID; metadata, database, dan arsip tetap berbasis UUID. Jangan memindahkan situs legacy atau mengganti URL tersimpan tanpa migrasi yang disetujui dan dapat di-rollback.

## Keamanan dan data
- Bind `127.0.0.1` saja; vhost baru menerima hostname `.localhost` milik situs dan menolak Host lain. Situs legacy tetap memakai Host loopback yang tersimpan. Adminer hanya untuk akun/database situs terpilih; browser login manual, tanpa password di URL. Jangan membuka firewall atau mengubah hosts tanpa izin eksplisit.
- Named pipe lokal, terbatas ke akun Windows aktif, pesan bertipe dan dibatasi ukurannya. Gunakan path absolut dan argumen terstruktur; tanpa shell untuk child runtime. Jangan stop proses berdasarkan nama atau PID tersimpan saja.
- Verifikasi sumber HTTPS resmi, ukuran dan SHA-256 sebelum ekstraksi atau eksekusi. Pertahankan instalasi staging tanpa overwrite, pembatas arsip dan penolakan traversal, ADS, nama khusus, serta symlink/reparse. Jangan melemahkan TLS atau pemeriksaan ACL lokal, termasuk pada ancestor runtime.
- Satu schema dan akun DB per UUID situs, bukan root DB. Gunakan OS RNG, DPAPI untuk admin DB, dan ACL privat untuk `wp-config.php`. Rahasia bukan argumen proses, log, output mentah WP-CLI, state, atau data Git. Stdin saja tidak cukup; buang output langkah yang dapat mengekspos rahasia.
- Apache memakai `FallbackResource` untuk permalink, `.htaccess` nonaktif, serta memblokir konfigurasi, file sensitif, dan eksekusi PHP di uploads. Jangan mengubah backend tanpa persetujuan dan bukti.
- Penghapusan memerlukan situs berhenti, sesi Adminer terkait ditutup, dan slug persis. Verifikasi root, UUID dan path; arsipkan file tanpa overwrite, hapus hanya schema dan user situs yang dikonfirmasi. Jangan hapus data lain, menimpa situs, atau menghapus marker recovery untuk memaksa start.
- Uji operasi destruktif di root sementara dengan fixture. Never stage credentials, site files, databases, backups, logs, or runtime binaries in Git. Jangan melewati kontrol keamanan demi build cepat.

## UI
- Windows chrome native, English, Segoe UI sistem, aksen `#0DB8B6`, SVG lokal, tema System/Light/Dark. Jangan unduh font, bundel font, atau meniru UI proprietary. Gunakan `crates/wepelocal-desktop/src/app.slint` dan aset UI aktif sebagai acuan desain.
- Sidebar: Sites, Add New Site, Tools, Settings, Support. Support hanya membuka URL resmi terverifikasi; jika belum ada, tampilkan tidak tersedia. Tidak ada phpMyAdmin, Network Access, monitor RAM/CPU, atau terminal WP-CLI interaktif pada scope ini.
- Pakai data backend, bukan contoh. Tampilkan status, progres, error, dan empty state yang jujur. Jangan gunakan persentase palsu. Kontrol tanpa dukungan backend disembunyikan atau ditandai tidak tersedia.
- Pointer pada tindakan yang sesuai; hover, pressed, disabled, dan keyboard focus jelas. Pastikan kontras, label, serta akses keyboard di kedua tema; cek clipping saat ukuran jendela/DPI berubah.

## Cara kerja agent
- `AGENTS.md` adalah sumber instruksi utama. Baca hanya source dan konteks yang relevan. Jangan memindai seluruh repo, membaca README/CHANGELOG tanpa kebutuhan, mengulang pekerjaan selesai, atau menjalankan audit menyeluruh tanpa diminta.
- Pahami tugas, tentukan komponen terdampak, selesaikan perubahan terkait, lalu pilih validasi. Gunakan solusi sederhana, error terstruktur, dan hindari panic/unwrap pada jalur data pengguna. Pertahankan fitur yang sudah stabil.
- Tiga Markdown utama saja: `AGENTS.md`, `README.md`, `CHANGELOG.md`. Jangan menambah Markdown atau laporan terpisah tanpa persetujuan; pertahankan lisensi dan atribusi pihak ketiga. Laporkan lewat percakapan: perubahan, file, tes, jumlah/durasi build, status, dan risiko yang belum diperiksa.

## Build dan testing (RAM 4 GB)
- Gunakan VS Developer PowerShell x64 dan toolchain terkunci di `rust-toolchain.toml`. Gunakan `.cargo/config.toml` dari root: satu job, target `x86_64-pc-windows-msvc`, cache `spikes/slint-native/target`, dan incremental dev default. Jangan timpa konfigurasi itu lewat environment. Jika dependency tetap dikompilasi ulang, aktifkan `CARGO_LOG=cargo::core::compiler::fingerprint=info` hanya saat build berikutnya yang diperlukan. Jangan ubah target, fitur, flag, toolchain atau profil tanpa alasan; hindari edit `Cargo.toml`, `Cargo.lock`, `build.rs` yang tidak perlu. Pakai `--locked`, dan `--offline` bila paket tersedia.
- Gabungkan perubahan, targetkan maksimal satu proses build per tugas. Jangan compile per file, rebuild tanpa perubahan relevan, atau compile runtime eksternal yang tidak berubah. `cargo clean` dan penghapusan target memerlukan persetujuan.
- Pilih satu: `cargo check -p <crate>` untuk validasi tipe, `cargo run -p <crate>` untuk uji langsung, `cargo build -p <crate>` untuk executable dev, atau `cargo test -p <crate> <filter>` untuk tes terkait. Jangan rangkai check, build dan run tanpa kebutuhan. Build tambahan hanya untuk error, tes gagal, perubahan lanjutan, atau kebutuhan yang jelas.
- Dokumentasi saja: tanpa build/tes aplikasi. UI saja: validasi komponen dan cek visual jika perlu. Bug kecil: tes fungsi dan pemanggil terdampak. Jangan ulang tes yang sudah lulus tanpa perubahan relevan.
- Runtime/core: pilih fixture Windows untuk PHP, MariaDB, Apache, lifecycle/proses, WordPress, portabilitas, keamanan, dan integritas data sesuai perubahan. Pengujian positif dan penolakan operasi tidak aman tetap wajib bila menyentuh batas keamanan.
- Full regression, fmt, Clippy dan release Windows x64 menjelang distribusi versi baru atau bila diminta. Jangan release build untuk perubahan minor. Jangan mengklaim hasil, performa, atau kompatibilitas yang belum diukur. Validasi benchmark pada perangkat referensi; pisahkan RAM browser dari stack.
