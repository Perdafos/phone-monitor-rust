# Phone Monitor — HP jadi MONITOR KEDUA (Rust)

PC ──H.264──▶ HP. Kabel USB dan Wi-Fi memakai protokol yang sama; HP mencoba kabel dulu, lalu Wi-Fi.

## Pemakaian
1. **PC**: jalankan `PhoneMonitor-Setup.exe` (terpasang + shortcut + langsung jalan). Pilih
   **[1] Monitor KEDUA**. Pertama kali: ffmpeg & adb diunduh otomatis, lalu muncul permintaan
   Administrator untuk memasang driver monitor virtual (Virtual Display Driver, bertanda tangan) —
   klik **Yes**, dan bila muncul "Windows Security" klik **Install**. Cukup sekali.
2. **HP**: pasang `PhoneMonitor.apk` (bangun dari source ini — lihat bawah). **APK harus dibangun dari
   source versi ini**; APK lama tidak cocok dengan host baru.
3. Buka aplikasi di HP. Di Windows: Settings → System → Display, HP muncul sebagai layar tambahan
   (mode *Extend*). Seret jendela ke tepi kanan layar.

Resolusi monitor virtual otomatis disesuaikan dengan layar HP (daftar ukuran HP umum sudah disiapkan);
bila tidak ada yang persis, gambar diberi pita hitam, tidak melar.

## Mendapatkan APK (GitHub Actions, gratis)
Upload seluruh isi folder ini ke repository GitHub (termasuk `.github/workflows/build.yml`), lalu
**Actions → build → Run workflow**. Unduh artifact `PhoneMonitor-Android`. Saat memperbarui, hapus dulu
aplikasi lama di HP (kunci penanda tangan dibuat baru tiap build).

## Opsi (jalankan lewat terminal)
    PhoneMonitor.exe --view extended|mirror --mode auto|wired|wireless
                     --encoder auto|h264_nvenc|h264_amf|h264_qsv|libx264 --fps 60 --mbps 15 --display N
`--display N` memaksa indeks output ddagrab (melewati deteksi otomatis).

## Monitor kedua tidak muncul di Settings > Display?
Monitor kedua muncul di **Settings → System → Display** (bukan di panel Cast/Win+K). Jalankan
`PhoneMonitor.exe --diagnose` (lewat terminal di folder `%LOCALAPPDATA%\PhoneMonitor`) dan lihat:
- daftar layar harus berisi `Virtual Display Driver` berstatus *aktif*;
- Device Manager → Display adapters harus ada *Virtual Display Driver* (bila *Disabled*, klik kanan → Enable).
Bila driver tercatat terpasang tetapi monitor tidak terdeteksi, jalankan ulang aplikasi: akan ditawari
"Pasang ulang driver?". Kirim hasil `--diagnose` bila masih bermasalah.

## Menghapus monitor virtual
Monitor virtual tetap ada selama driver aktif (juga saat HP dicabut). Matikan lewat
Device Manager → Display adapters → *Virtual Display Driver* → Disable / Uninstall.

## Cara kerja
HP kirim ukuran layarnya → PC memilih resolusi monitor virtual yang paling cocok → ffmpeg merekam
monitor itu (DXGI + encoder GPU, tanpa B-frame) → host Rust memotong per-frame, membuang frame bila
jaringan tertinggal, lanjut di keyframe → TCP_NODELAY → HP: MediaCodec hardware → Surface langsung.
Kabel = `adb reverse tcp:7000`; Wi-Fi = beacon UDP :7001.

## Bila pemasangan otomatis gagal
Host otomatis kembali ke mode mirror. Pasang driver manual (https://github.com/VirtualDrivers/Virtual-Display-Driver),
lalu jalankan `PhoneMonitor.exe --view extended`.

## Batasan
- Wi-Fi tidak terenkripsi/terotentikasi → hanya di jaringan tepercaya. Mode kabel hanya localhost.
- Belum ada input sentuh dan audio. Monitor kedua hanya untuk Windows (Linux/macOS: mirror).
