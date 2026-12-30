# Changelog

## 0.1.0 — Build uji lokal

- Desktop Windows x64 dengan Slint native, daftar situs, pembuatan WordPress dari runtime terverifikasi, dan Start/Stop melalui supervisor. Operasi menampilkan tahap dan waktu berjalan tanpa estimasi persentase.
- Apache Portable + PHP Thread Safe/mod_php menggantikan eksperimen PHP built-in server. Pretty permalink dan loopback lulus pada fixture. MariaDB dibagi per root dengan akun database terpisah, kredensial admin DPAPI, dan perlindungan pemulihan setelah crash.
- Stabilisasi: Adminer untuk database situs terpilih, salin password atas tindakan pengguna, dan Delete Site dengan konfirmasi slug, arsip file tanpa overwrite, serta penghapusan schema dan akun yang bersangkutan.
- Validasi stabilisasi: Clippy dan tes integrasi Windows pada root sementara lulus untuk start/stop, HTTP halaman depan/WP Admin, login Adminer, penolakan penghapusan tidak aman, dan preservasi database lain. Build release Windows x64 selesai; jendela native dibuka dan ditutup dengan exit code 0. Pengujian penuh workspace dihentikan sebelum selesai. Interaksi GUI menyeluruh, clipboard, DPI, benchmark perangkat 4 GB, dan pemeriksaan distribusi publik belum dinyatakan lulus.
- Workspace utama mengecualikan spike Slint. Dokumentasi internal dikonsolidasikan menjadi tiga file utama; versi lama tersimpan di checkpoint Git `8d41512`.
