//! Phone Monitor — pengirim layar (PC).
//! Klik dua kali = jalan: mencari/mengunduh ffmpeg & adb, memilih encoder GPU otomatis, dan
//! (Windows) membuat HP menjadi MONITOR KEDUA lewat monitor virtual, atau mirror layar utama.
//! Capture+encode dikerjakan ffmpeg; Rust memotong stream per-frame dan mengirimnya dengan
//! latensi minimum.
mod modes;
#[cfg(not(windows))]
#[path = "nowin.rs"]
mod sys;
#[cfg(windows)]
#[path = "win.rs"]
mod sys;

use proto::{ClientHello, Hello, BEACON_PORT, TCP_PORT};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Auto,
    Wired,
    Wireless,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Extended, // HP = monitor kedua (monitor virtual)
    Mirror,   // HP menampilkan ulang layar utama
}

struct Cfg {
    mode: Mode,
    view: View,
    fps: u32,
    mbps: u32,
    encoder: String,
    display: Option<u32>, // paksa indeks output ddagrab
    ffmpeg: PathBuf,
}

/// Bila encoder hardware gagal total, sesi berikutnya otomatis memakai libx264.
static FALLBACK: AtomicBool = AtomicBool::new(false);

const VDD_URL: &str = "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/26.12.3/VirtualDisplayDriver-x64.Driver.Only.zip";
const VDD_DIR: &str = r"C:\VirtualDisplayDriver";

fn other(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Other, m.to_string())
}

fn parse() -> (Cfg, bool) {
    let mut c = Cfg {
        mode: Mode::Auto,
        view: View::Extended,
        fps: 60,
        mbps: 15,
        encoder: "auto".into(),
        display: None,
        ffmpeg: PathBuf::new(),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let interactive = args.is_empty();
    let mut it = args.into_iter();
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_default();
        match k.as_str() {
            "--mode" => {
                c.mode = match v.as_str() {
                    "wired" => Mode::Wired,
                    "wireless" => Mode::Wireless,
                    _ => Mode::Auto,
                }
            }
            "--view" => c.view = if v == "mirror" { View::Mirror } else { View::Extended },
            "--fps" => c.fps = v.parse().unwrap_or(60).max(1),
            "--mbps" => c.mbps = v.parse().unwrap_or(15).max(1),
            "--encoder" => c.encoder = v,
            "--display" => c.display = v.parse().ok(),
            _ => eprintln!("flag tidak dikenal: {k}"),
        }
    }
    (c, interactive)
}

fn ask(prompt: &str) -> String {
    eprint!("{prompt}");
    let mut s = String::new();
    let _ = io::stdin().read_line(&mut s);
    s.trim().to_string()
}

fn ask_menu(c: &mut Cfg) {
    eprintln!("=== Phone Monitor ===");
    eprintln!("Tampilan di HP:");
    eprintln!("  [1] Monitor KEDUA (extended) - perlu driver monitor virtual, dipasang otomatis (default)");
    eprintln!("  [2] Mirror layar utama");
    c.view = if ask("Pilih (Enter = 1): ") == "2" { View::Mirror } else { View::Extended };
    eprintln!("Koneksi:");
    eprintln!("  [1] Otomatis: kabel USB + Wi-Fi sekaligus (default)");
    eprintln!("  [2] Kabel USB saja (paling aman & paling rendah delay)");
    eprintln!("  [3] Wi-Fi saja");
    c.mode = match ask("Pilih (Enter = 1): ").as_str() {
        "2" => Mode::Wired,
        "3" => Mode::Wireless,
        _ => Mode::Auto,
    };
}

// ---------- mencari / mengunduh ffmpeg & adb ----------

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn tools_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PhoneMonitor")
        .join("bin")
}

fn works(p: &Path, arg: &str) -> bool {
    Command::new(p)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Urutan cari: di samping .exe, di folder tools, lalu PATH.
fn locate(rel: &str, arg: &str) -> Option<PathBuf> {
    let file = Path::new(rel).file_name()?.to_owned();
    let mut c = Vec::new();
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        c.push(d.join(&file));
    }
    c.push(tools_dir().join(rel));
    c.push(PathBuf::from(&file));
    c.into_iter().find(|p| works(p, arg))
}

/// Unduh zip dengan curl.exe & ekstrak (semua, atau anggota tertentu) dengan tar (bawaan Windows 10/11).
#[cfg(windows)]
fn fetch(url: &str, members: &[&str], dest: &Path) -> bool {
    let _ = std::fs::create_dir_all(dest);
    let zip = dest.join("_dl.zip");
    let ok = Command::new("curl.exe").args(["-L", "--fail", "-o"]).arg(&zip).arg(url).status().map(|s| s.success()).unwrap_or(false)
        && Command::new("tar").arg("-xf").arg(&zip).arg("-C").arg(dest).args(members).status().map(|s| s.success()).unwrap_or(false);
    let _ = std::fs::remove_file(&zip);
    ok
}

#[cfg(not(windows))]
fn fetch(_: &str, _: &[&str], _: &Path) -> bool {
    false
}

fn get_ffmpeg() -> Option<PathBuf> {
    if let Some(p) = locate(&exe("ffmpeg"), "-version") {
        return Some(p);
    }
    eprintln!("ffmpeg belum ada -> mengunduh (sekali saja, +-90 MB)...");
    let d = tools_dir();
    let inner = "ffmpeg-master-latest-win64-gpl";
    let url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
    if fetch(url, &[&format!("{inner}/bin/ffmpeg.exe")], &d) {
        let _ = std::fs::rename(d.join(inner).join("bin").join("ffmpeg.exe"), d.join("ffmpeg.exe"));
        let _ = std::fs::remove_dir_all(d.join(inner));
    }
    locate(&exe("ffmpeg"), "-version")
}

fn get_adb() -> Option<PathBuf> {
    let rel = format!("platform-tools/{}", exe("adb"));
    if let Some(p) = locate(&rel, "version") {
        return Some(p);
    }
    eprintln!("adb belum ada -> mengunduh platform-tools (sekali saja)...");
    fetch(
        "https://dl.google.com/android/repository/platform-tools-latest-windows.zip",
        &["platform-tools/adb.exe", "platform-tools/AdbWinApi.dll", "platform-tools/AdbWinUsbApi.dll"],
        &tools_dir(),
    );
    locate(&rel, "version")
}

/// Mencoba encode 2 frame dengan tiap encoder GPU; yang berhasil dipakai.
fn pick_encoder(ff: &Path) -> String {
    for e in ["h264_nvenc", "h264_amf", "h264_qsv"] {
        let ok = Command::new(ff)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=640x360:r=30"])
            .args(["-frames:v", "2", "-c:v", e, "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return e.into();
        }
    }
    "libx264".into()
}

// ---------- monitor virtual (Windows) ----------

fn wait_virtual(secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if sys::find_virtual().is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(500));
    }
    sys::find_virtual().is_some()
}

/// Dijalankan dalam proses ber-hak Administrator (`PhoneMonitor.exe --setup-driver`).
fn setup_driver() -> io::Result<()> {
    eprintln!("=== Memasang driver monitor virtual ===");
    let dir = PathBuf::from(VDD_DIR);
    std::fs::create_dir_all(&dir)?;
    eprintln!("Mengunduh driver (Virtual Display Driver, bertanda tangan)...");
    if !fetch(VDD_URL, &[], &dir) {
        return Err(other("gagal mengunduh/mengekstrak driver"));
    }
    // Daftar resolusi: ukuran layar HP umum, supaya pas tanpa pita hitam.
    let xml_path = dir.join("vdd_settings.xml");
    let xml = std::fs::read_to_string(&xml_path)?;
    let mut res = String::from("<resolutions>\n");
    for (w, h) in [
        (1280, 720), (1600, 720), (1920, 1080), (2160, 1080), (2280, 1080), (2340, 1080), (2400, 1080),
        (2412, 1080), (2560, 1080), (2640, 1200), (2560, 1440), (1920, 1200), (2000, 1200), (2560, 1600), (2048, 1536),
    ] {
        res += &format!("<resolution><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>\n");
    }
    res += "</resolutions>";
    let glob = "<global><g_refresh_rate>60</g_refresh_rate><g_refresh_rate>90</g_refresh_rate><g_refresh_rate>120</g_refresh_rate></global>\n";
    if let (Some(a), Some(b)) = (xml.find("<global>"), xml.find("</resolutions>")) {
        let new = format!("{}{}{}{}", &xml[..a], glob, res, &xml[b + "</resolutions>".len()..]);
        std::fs::write(&xml_path, new)?;
    }
    eprintln!("Memasang driver... (bila muncul jendela 'Windows Security', klik Install)");
    sys::install_driver(&dir.join("MttVDD.inf")).map_err(|e| other(&e))?;
    let _ = std::fs::write(dir.join("installed.flag"), "ok");
    eprintln!("Menunggu monitor virtual muncul...");
    if wait_virtual(20) {
        eprintln!("Berhasil: monitor virtual aktif.");
        Ok(())
    } else {
        eprintln!("{}", sys::describe());
        Err(other("driver terpasang tetapi monitor virtual belum muncul (coba restart PC)"))
    }
}

/// Memastikan monitor virtual ada DAN aktif sebagai layar tambahan; memasang driver (UAC) bila perlu.
fn ensure_virtual(fps: u32) -> bool {
    let flag = Path::new(VDD_DIR).join("installed.flag");
    if sys::find_virtual().is_none() {
        if flag.exists() {
            eprintln!("Driver tercatat sudah terpasang, tetapi monitor virtual tidak terdeteksi.");
            eprintln!("{}", sys::describe());
            if ask("Pasang ulang driver? [y/N]: ").to_lowercase() != "y" {
                eprintln!("Cek juga: Device Manager -> Display adapters -> 'Virtual Display Driver' (aktifkan bila Disabled).");
                return false;
            }
            let _ = std::fs::remove_file(&flag);
        }
        eprintln!("Monitor virtual belum ada -> memasang driver. Klik 'Yes' pada permintaan Administrator.");
        let me = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        let st = Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!("Start-Process -FilePath '{me}' -ArgumentList '--setup-driver' -Verb RunAs -Wait"))
            .status();
        if !st.map(|s| s.success()).unwrap_or(false) {
            eprintln!("Pemasangan dibatalkan/gagal.");
        }
        wait_virtual(10);
    }
    let Some(v) = sys::find_virtual() else {
        eprintln!("{}", sys::describe());
        return false;
    };
    if !sys::is_attached(&v) {
        // Aktifkan sekarang (bukan menunggu HP tersambung) supaya langsung tampil di Settings > Display.
        eprintln!("Mengaktifkan {v} sebagai layar tambahan...");
        let m = modes::best_mode(&sys::modes(&v), 1920, 1080, fps).unwrap_or(modes::Mode { w: 1920, h: 1080, hz: 60 });
        if !sys::set_mode(&v, m) {
            eprintln!("Peringatan: Windows menolak mengaktifkan monitor virtual.\n{}", sys::describe());
        }
    }
    true
}

fn diagnose() {
    eprintln!("=== Diagnosa Phone Monitor ===");
    eprintln!("{}", sys::describe());
    eprintln!("Folder driver {VDD_DIR}: {}", if Path::new(VDD_DIR).exists() { "ada" } else { "TIDAK ada" });
    eprintln!("Penanda terpasang: {}", if Path::new(VDD_DIR).join("installed.flag").exists() { "ada" } else { "TIDAK ada" });
    eprintln!("\nPerangkat display menurut Windows (pnputil):");
    let _ = Command::new("pnputil").args(["/enum-devices", "/class", "Display"]).status();
}

// ---------- rencana capture ----------

struct Plan {
    adapter: u32,
    output: u32,
    out: (u32, u32), // ukuran stream (0,0 = tidak diketahui)
    pad: bool,       // letterbox ke rasio layar HP
}

fn prepare(c: &Cfg, phone: (u32, u32)) -> Plan {
    let mut plan = Plan { adapter: 0, output: c.display.unwrap_or(0), out: (0, 0), pad: false };
    if !cfg!(windows) || c.display.is_some() {
        return plan;
    }
    let mut target = None;
    let mut src = (0u32, 0u32);
    if c.view == View::Extended {
        if let Some(v) = sys::find_virtual() {
            if let Some(m) = modes::best_mode(&sys::modes(&v), phone.0, phone.1, c.fps) {
                eprintln!("Monitor virtual {v}: {}x{} @ {} Hz (HP {}x{})", m.w, m.h, m.hz, phone.0, phone.1);
                if sys::set_mode(&v, m) {
                    thread::sleep(Duration::from_millis(1200)); // beri waktu Windows menata ulang
                } else {
                    eprintln!("Peringatan: gagal mengubah resolusi monitor virtual.");
                }
                src = (m.w, m.h);
            }
            target = Some(v);
        } else {
            eprintln!("Monitor virtual tidak ditemukan -> sementara mirror layar utama.");
        }
    }
    if let Some(n) = target.or_else(sys::primary) {
        if src.0 == 0 {
            if let Some(m) = sys::current(&n) {
                src = (m.w, m.h);
            }
        }
        if let Some((a, o)) = sys::dxgi_index(&n) {
            plan.adapter = a;
            plan.output = o;
        } else {
            eprintln!("Peringatan: indeks DXGI untuk {n} tidak ketemu, memakai output 0.");
        }
    }
    let (out, pad) = modes::fit_out(src.0, src.1, phone.0, phone.1);
    plan.out = out;
    plan.pad = pad;
    plan
}

// ---------- ffmpeg & pemecah frame ----------

fn add(a: &mut Vec<String>, xs: &[&str]) {
    a.extend(xs.iter().map(|x| x.to_string()));
}

fn encoder_of(c: &Cfg) -> &str {
    if FALLBACK.load(Ordering::Relaxed) {
        "libx264"
    } else {
        &c.encoder
    }
}

fn ffmpeg_args(c: &Cfg, p: &Plan) -> Vec<String> {
    let enc = encoder_of(c);
    let mut a = Vec::new();
    add(&mut a, &["-hide_banner", "-loglevel", "error"]);
    let fps = c.fps.to_string();

    if cfg!(windows) {
        if p.adapter > 0 {
            add(&mut a, &["-init_hw_device", &format!("d3d11va=dev:{}", p.adapter), "-filter_hw_device", "dev"]);
        }
        // DXGI Desktop Duplication: frame tetap di GPU.
        add(&mut a, &["-f", "lavfi", "-i", &format!("ddagrab=output_idx={}:framerate={}", p.output, c.fps)]);
    } else {
        let d = std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".into());
        add(&mut a, &["-f", "x11grab", "-framerate", &fps, "-i", &d]);
    }

    // Jalur GPU langsung (tanpa copy ke CPU) hanya untuk NVENC/AMF tanpa letterbox.
    let gpu_direct = cfg!(windows) && matches!(enc, "h264_nvenc" | "h264_amf") && !p.pad;
    if !gpu_direct {
        let hw = if cfg!(windows) { "hwdownload,format=bgra," } else { "" };
        let (ow, oh) = p.out;
        let pad = if p.pad {
            format!("scale={ow}:{oh}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={ow}:{oh}:(ow-iw)/2:(oh-ih)/2,")
        } else {
            String::new()
        };
        add(&mut a, &["-vf", &format!("{hw}{pad}format=yuv420p")]);
    }

    add(&mut a, &["-c:v", enc]);
    match enc {
        "h264_nvenc" => add(&mut a, &["-preset", "p1", "-tune", "ll", "-rc", "cbr", "-zerolatency", "1"]),
        "h264_qsv" => add(&mut a, &["-preset", "veryfast", "-look_ahead", "0"]),
        "h264_amf" => add(&mut a, &["-usage", "ultralowlatency", "-quality", "speed"]),
        _ => add(&mut a, &["-preset", "ultrafast", "-tune", "zerolatency"]),
    }
    let rate = format!("{}M", c.mbps);
    let bufsize = format!("{}k", (c.mbps * 1000 / c.fps).max(1)); // ~1 frame: buffer rate-control kecil
    add(
        &mut a,
        &[
            "-bf", "0", "-g", &fps, "-b:v", &rate, "-maxrate", &rate, "-bufsize", &bufsize,
            "-bsf:v", "h264_metadata=aud=insert", // penanda batas frame (AUD)
            "-flush_packets", "1", "-f", "h264", "pipe:1",
        ],
    );
    a
}

/// Mencari awal AUD (NAL tipe 9) berikutnya mulai dari `from`.
fn find_aud(b: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 3 < b.len() {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 && (b[i + 3] & 0x1f) == 9 {
            return Some(if i > 0 && b[i - 1] == 0 { i - 1 } else { i });
        }
        i += 1;
    }
    None
}

fn is_key(au: &[u8]) -> bool {
    au.windows(4).any(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && (w[3] & 0x1f) == 5)
}

#[derive(Default)]
struct Splitter {
    buf: Vec<u8>,
}

impl Splitter {
    fn push(&mut self, data: &[u8], mut emit: impl FnMut(&[u8])) {
        self.buf.extend_from_slice(data);
        while let Some(end) = find_aud(&self.buf, 4) {
            emit(&self.buf[..end]);
            self.buf.drain(..end);
        }
    }
}

fn serve(mut sock: TcpStream, c: &Cfg) -> io::Result<()> {
    sock.set_nodelay(true)?;
    sock.set_read_timeout(Some(Duration::from_secs(3)))?;
    let ClientHello { width, height } = proto::read_client_hello(&mut sock)?;
    let plan = prepare(c, (width as u32, height as u32));
    proto::write_hello(&mut sock, Hello { width: plan.out.0 as u16, height: plan.out.1 as u16, fps: c.fps as u8 })?;

    // ffmpeg hanya jalan selama ada HP yang terhubung -> hemat CPU/GPU.
    let mut ff = Command::new(&c.ffmpeg).args(ffmpeg_args(c, &plan)).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
    let mut out = ff.stdout.take().unwrap();

    let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(2);
    let start = Instant::now();
    thread::spawn(move || {
        let mut sp = Splitter::default();
        let mut chunk = vec![0u8; 128 * 1024];
        let mut need_key = true; // mulai (dan pulih dari frame terbuang) hanya di keyframe
        loop {
            let n = match out.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            let mut gone = false;
            sp.push(&chunk[..n], |au| {
                let key = is_key(au);
                if need_key && !key {
                    return;
                }
                match tx.try_send((start.elapsed().as_micros() as u64, au.to_vec())) {
                    Ok(()) => {
                        if key {
                            need_key = false
                        }
                    }
                    // Jaringan tertinggal: BUANG frame, jangan antre -> latensi tidak menumpuk.
                    Err(TrySendError::Full(_)) => need_key = true,
                    Err(TrySendError::Disconnected(_)) => gone = true,
                }
            });
            if gone {
                return;
            }
        }
    });

    let mut sent = 0u32;
    let res = rx.iter().try_for_each(|(pts, au)| {
        sent += 1;
        proto::write_frame(&mut sock, pts, &au)
    });
    let _ = ff.kill();
    let _ = ff.wait();
    if res.is_ok() && sent == 0 && !FALLBACK.swap(true, Ordering::Relaxed) {
        eprintln!("Encoder GPU gagal -> beralih ke software (libx264), HP akan tersambung ulang otomatis.");
    }
    res
}

// ---------- penemuan & kabel ----------

fn primary_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?; // tidak mengirim paket; hanya memilih antarmuka utama
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(v) => Some(v),
        _ => None,
    }
}

fn beacon_loop() {
    let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { return };
    let _ = s.set_broadcast(true);
    let msg = proto::beacon_msg();
    loop {
        let _ = s.send_to(&msg, ("255.255.255.255", BEACON_PORT));
        if let Some(ip) = primary_ip() {
            let o = ip.octets();
            let _ = s.send_to(&msg, (Ipv4Addr::new(o[0], o[1], o[2], 255), BEACON_PORT));
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn adb_reverse_loop(adb: PathBuf) {
    let p = format!("tcp:{TCP_PORT}");
    loop {
        let _ = Command::new(&adb)
            .args(["reverse", p.as_str(), p.as_str()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        thread::sleep(Duration::from_secs(3)); // otomatis pulih saat kabel dicabut-colok
    }
}

fn pause() {
    eprint!("\nTekan Enter untuk menutup...");
    let _ = io::stdin().read_line(&mut String::new());
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--diagnose") {
        diagnose();
        pause();
        return;
    }
    let setup = std::env::args().nth(1).as_deref() == Some("--setup-driver");
    let r = if setup { setup_driver() } else { run() };
    if let Err(e) = &r {
        eprintln!("\nGAGAL: {e}");
    }
    if setup || r.is_err() {
        pause();
    }
    if r.is_err() {
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let (mut c, interactive) = parse();
    if interactive {
        ask_menu(&mut c);
    }
    c.ffmpeg = get_ffmpeg().ok_or_else(|| other("ffmpeg tidak ditemukan dan gagal diunduh. Pasang ffmpeg lalu coba lagi."))?;
    if c.encoder == "auto" {
        eprintln!("Mencari encoder GPU...");
        c.encoder = pick_encoder(&c.ffmpeg);
    }
    eprintln!("Encoder: {}", c.encoder);

    if c.view == View::Extended && c.display.is_none() {
        if !cfg!(windows) {
            eprintln!("Monitor kedua hanya didukung di Windows -> memakai mirror.");
            c.view = View::Mirror;
        } else if !ensure_virtual(c.fps) {
            eprintln!("Monitor virtual tidak tersedia -> memakai mirror layar utama.");
            c.view = View::Mirror;
        }
    }

    let use_usb = c.mode != Mode::Wireless;
    let use_wifi = c.mode != Mode::Wired;
    let adb = if use_usb { get_adb() } else { None };
    if use_usb && adb.is_none() {
        if c.mode == Mode::Wired {
            return Err(other("adb tidak ditemukan dan gagal diunduh."));
        }
        eprintln!("Peringatan: adb tidak ada -> mode kabel dimatikan, Wi-Fi tetap jalan.");
    }

    // Hanya-kabel: dengarkan localhost saja (tidak terbuka ke jaringan).
    let bind = if use_wifi { "0.0.0.0" } else { "127.0.0.1" };
    let listener = TcpListener::bind((bind, TCP_PORT))?;

    if let Some(a) = adb {
        thread::spawn(move || adb_reverse_loop(a));
        eprintln!("Kabel : colok USB, aktifkan USB debugging, lalu izinkan komputer ini di layar HP.");
    }
    if use_wifi {
        thread::spawn(beacon_loop);
        if let Some(ip) = primary_ip() {
            eprintln!("Wi-Fi : IP PC {ip}. HP dan PC harus satu jaringan (disarankan 5 GHz).");
        }
        eprintln!("        (Izinkan Windows Firewall bila diminta. Jaringan tidak terenkripsi: pakai di jaringan tepercaya.)");
    }
    let tampil = if c.view == View::Extended { "monitor KEDUA" } else { "mirror layar utama" };
    eprintln!("\nSiap ({tampil}). Buka aplikasi Phone Monitor di HP. Tutup jendela ini untuk berhenti.");

    for s in listener.incoming() {
        match s {
            Ok(s) => {
                eprintln!("HP terhubung: {:?}", s.peer_addr());
                let r = serve(s, &c);
                eprintln!("sesi selesai: {}", r.map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string()));
            }
            Err(e) => eprintln!("accept gagal: {e}"),
        }
    }
    Ok(())
}
