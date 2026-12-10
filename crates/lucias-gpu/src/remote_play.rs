//! Built-in opt-in Remote Play server (`LUCIAS_REMOTE_PLAY=1`, off by default).
//!
//! Streams hardware-encoded H.264 (via NVIDIA NVENC `ffmpeg` pipe) over a
//! full-duplex WebSocket (`/ws?pin=...`) to iOS Safari `VideoDecoder` (WebCodecs)
//! with automatic MJPEG fallback (`/stream?pin=...`), and accepts ultra-low-latency
//! touch/gamepad input over the same WebSocket into virtual pad slot 0.
//!
//! Byte flow (one host readback at most, only while a viewer is active):
//!   card backbuffer -> `Pool::ReadBack` buffer (GPU copy) -> mapped on present
//!   thread, `dst_h` rows copied once into a `Vec<u8>` (~2.7 MB at 720p) and
//!   unmapped immediately -> background worker converts to RGB24 and pipes into
//!   `ffmpeg -c:v h264_nvenc -tune ull -zerolatency 1 -aud 1` -> H.264 Access
//!   Units split on AUD (`00 00 00 01 09`) and broadcast as WebSocket binary
//!   frames `[is_key: u8, annex_b...]` (with JPEG encoded only if an MJPEG or
//!   `/frame.jpg` client is active).
//!
//! Environment switches (read once):
//! - `LUCIAS_REMOTE_PLAY=1`: enable Remote Play server (default off).
//! - `LUCIAS_REMOTE_PORT`: localhost TCP port (default `8787`).
//! - `LUCIAS_REMOTE_PIN`: required PIN (random 6-digit PIN if unset).
//! - `LUCIAS_REMOTE_WIDTH`: max stream width, 480..=1280 (default `1280`).
//! - `LUCIAS_REMOTE_FPS`: target capture rate, 5..=60 (default `30`).
//! - `LUCIAS_REMOTE_BITRATE`: H.264 NVENC bitrate in kbps, 800..=10000 (default `2800`).
//! - `LUCIAS_REMOTE_QUALITY`: fallback MJPEG quality, 30..=90 (default `58`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, ID3D12Fence, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};

type InputHandler = fn(u32, f32, f32, f32, f32, f32, f32);

struct Config {
    enabled: bool,
    port: u16,
    pin: String,
    init_width: u32,
    init_interval_ms: u64,
    bitrate_kbps: u32,
}

static CONFIG: OnceLock<Config> = OnceLock::new();
static INPUT_HANDLER: OnceLock<InputHandler> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static ENCODER_BUSY: AtomicBool = AtomicBool::new(false);
static FENCE_BUSY: AtomicBool = AtomicBool::new(false);
static LAST_VIEWER_MS: AtomicU64 = AtomicU64::new(0);
static LAST_MJPEG_MS: AtomicU64 = AtomicU64::new(0);
static LAST_H264_MS: AtomicU64 = AtomicU64::new(0);
static LAST_CAPTURE_MS: AtomicU64 = AtomicU64::new(0);
static START_TIME: OnceLock<Instant> = OnceLock::new();

static LIVE_WIDTH: AtomicU32 = AtomicU32::new(1280);
static LIVE_INTERVAL_MS: AtomicU64 = AtomicU64::new(33);
static LIVE_QUALITY: AtomicU8 = AtomicU8::new(58);

struct FrameSlot {
    seq: u64,
    jpeg: Arc<Vec<u8>>,
}

struct H264Slot {
    seq: u64,
    is_key: bool,
    au: Arc<Vec<u8>>,
}

static LATEST_FRAME: OnceLock<(Mutex<FrameSlot>, Condvar)> = OnceLock::new();
static LATEST_H264: OnceLock<(Mutex<H264Slot>, Condvar)> = OnceLock::new();
static ENCODE_TX: OnceLock<mpsc::SyncSender<RawFrame>> = OnceLock::new();
static FENCE_TX: OnceLock<mpsc::SyncSender<FenceJob>> = OnceLock::new();

struct FenceJob {
    fence: ID3D12Fence,
    value: u64,
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

struct RawFrame {
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
    row_bytes: usize,
    format: DXGI_FORMAT,
    rows: Vec<u8>,
}

fn config() -> &'static Config {
    CONFIG.get_or_init(|| {
        let enabled = std::env::var("LUCIAS_REMOTE_PLAY")
            .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false);
        let port = std::env::var("LUCIAS_REMOTE_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(8787);
        let pin = std::env::var("LUCIAS_REMOTE_PIN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos();
                let pid = std::process::id();
                let code = (nanos ^ pid.wrapping_mul(2654435761)) % 900_000 + 100_000;
                format!("{code:06}")
            });
        let init_width = std::env::var("LUCIAS_REMOTE_WIDTH")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1280)
            .clamp(480, 1280);
        let fps = std::env::var("LUCIAS_REMOTE_FPS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(30)
            .clamp(5, 60);
        let init_quality = std::env::var("LUCIAS_REMOTE_QUALITY")
            .ok()
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(58)
            .clamp(30, 90);
        let bitrate_kbps = std::env::var("LUCIAS_REMOTE_BITRATE")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(2800)
            .clamp(800, 10_000);
        let init_interval_ms = (1000 / fps).max(16);
        LIVE_WIDTH.store(init_width, Ordering::Relaxed);
        LIVE_INTERVAL_MS.store(init_interval_ms, Ordering::Relaxed);
        LIVE_QUALITY.store(init_quality, Ordering::Relaxed);
        Config {
            enabled,
            port,
            pin,
            init_width,
            init_interval_ms,
            bitrate_kbps,
        }
    })
}

/// Raises the current thread's Windows scheduling priority so Remote Play
/// capture, encoding, and WebSocket I/O stay responsive under heavy game CPU load.
fn boost_current_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: GetCurrentThread returns a pseudo-handle valid for the calling thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

fn now_ms() -> u64 {
    START_TIME
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

fn frame_store() -> &'static (Mutex<FrameSlot>, Condvar) {
    LATEST_FRAME.get_or_init(|| {
        (
            Mutex::new(FrameSlot {
                seq: 0,
                jpeg: Arc::new(Vec::new()),
            }),
            Condvar::new(),
        )
    })
}

fn h264_store() -> &'static (Mutex<H264Slot>, Condvar) {
    LATEST_H264.get_or_init(|| {
        (
            Mutex::new(H264Slot {
                seq: 0,
                is_key: false,
                au: Arc::new(Vec::new()),
            }),
            Condvar::new(),
        )
    })
}

/// Registers the virtual gamepad callback (wired from `apps/lucias` into `lucias_hle::modules::gameinput::set_remote_pad`).
pub fn set_input_handler(cb: InputHandler) {
    let _ = INPUT_HANDLER.set(cb);
}

/// Returns whether Remote Play is enabled via `LUCIAS_REMOTE_PLAY=1`.
pub fn enabled() -> bool {
    config().enabled
}

/// Starts the localhost HTTP/WebSocket server and background encoder thread if `LUCIAS_REMOTE_PLAY=1`.
/// Safe to call multiple times; starts at most once.
pub fn start() {
    let cfg = config();
    if !cfg.enabled || STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = START_TIME.set(Instant::now());
    let _ = frame_store();
    let _ = h264_store();

    let (tx, rx) = mpsc::sync_channel::<RawFrame>(1);
    let _ = ENCODE_TX.set(tx);
    let bitrate_kbps = cfg.bitrate_kbps;
    let _ = std::thread::Builder::new()
        .name("remote-play-enc".into())
        .spawn(move || {
            boost_current_thread();
            encoder_loop(rx, bitrate_kbps);
        });

    let (ftx, frx) = mpsc::sync_channel::<FenceJob>(1);
    let _ = FENCE_TX.set(ftx);
    let _ = std::thread::Builder::new()
        .name("remote-play-fence".into())
        .spawn(move || {
            boost_current_thread();
            fence_wait_loop(frx);
        });

    let addr = format!("127.0.0.1:{}", cfg.port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(addr, error = %e, "remote_play: failed to bind HTTP listener");
            return;
        }
    };
    tracing::info!(
        url = %format!("http://{addr}/?pin={}", cfg.pin),
        width = cfg.init_width,
        interval_ms = cfg.init_interval_ms,
        bitrate_kbps = cfg.bitrate_kbps,
        "remote_play: listening on localhost (H.264 NVENC WS + MJPEG fallback)"
    );
    println!(
        "remote play    http://{addr}/?pin={} (PIN: {}, H.264 NVENC + WS)",
        cfg.pin, cfg.pin
    );

    let _ = std::thread::Builder::new()
        .name("remote-play-http".into())
        .spawn(move || {
            boost_current_thread();
            for stream in listener.incoming().flatten() {
                let _ = std::thread::Builder::new()
                    .name("remote-play-conn".into())
                    .spawn(move || {
                        boost_current_thread();
                        handle_client(stream);
                    });
            }
        });
}

/// Returns true on the D3D12 present thread when a new readback frame should be
/// captured for Remote Play. Zero work when disabled or no viewer is active.
pub(crate) fn wants_frame() -> bool {
    let cfg = config();
    if !cfg.enabled || !STARTED.load(Ordering::Acquire) {
        return false;
    }
    if ENCODER_BUSY.load(Ordering::Acquire) || FENCE_BUSY.load(Ordering::Acquire) {
        return false;
    }
    let now = now_ms();
    let last_viewer = LAST_VIEWER_MS.load(Ordering::Relaxed);
    if last_viewer == 0 || now.saturating_sub(last_viewer) > 15_000 {
        return false;
    }
    let last_cap = LAST_CAPTURE_MS.load(Ordering::Relaxed);
    let interval = LIVE_INTERVAL_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last_cap) < interval {
        return false;
    }
    LAST_CAPTURE_MS.store(now, Ordering::Relaxed);
    true
}

fn format_bpp(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

/// Queues an asynchronous GPU readback buffer (recorded on `dlssfg`'s list) to
/// be mapped and encoded as soon as `fence` reaches `value`, without stalling
/// the frame-generation pacer thread.
pub(crate) fn submit_read_back_after_fence(
    fence: ID3D12Fence,
    value: u64,
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    FENCE_BUSY.store(true, Ordering::Release);
    let job = FenceJob {
        fence,
        value,
        buffer,
        footprint,
    };
    if let Some(tx) = FENCE_TX.get() {
        match tx.try_send(job) {
            Ok(()) => return,
            Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) => {
                // Never drop `job.buffer` while the GPU is still copying into it.
                wait_for_fence_sync(&job.fence, job.value);
                FENCE_BUSY.store(false, Ordering::Release);
                return;
            }
        }
    }
    wait_for_fence_sync(&job.fence, job.value);
    FENCE_BUSY.store(false, Ordering::Release);
}

fn wait_for_fence_sync(fence: &ID3D12Fence, value: u64) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    // SAFETY: `fence` is a live D3D12 fence.
    unsafe {
        if fence.GetCompletedValue() >= value {
            return;
        }
        if let Ok(ev) = CreateEventW(None, false, false, None) {
            if fence.SetEventOnCompletion(value, ev).is_ok() {
                let _ = WaitForSingleObject(ev, 2000);
            }
            let _ = CloseHandle(ev);
        }
    }
}

fn fence_wait_loop(rx: mpsc::Receiver<FenceJob>) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    // SAFETY: creates an auto-reset unnamed Win32 event owned by this thread.
    let Ok(ev) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    while let Ok(job) = rx.recv() {
        // SAFETY: `job.fence` is a live D3D12 fence and `ev` is a valid event handle.
        let ready = unsafe {
            if job.fence.GetCompletedValue() >= job.value {
                true
            } else if job.fence.SetEventOnCompletion(job.value, ev).is_ok() {
                WaitForSingleObject(ev, 2000) == windows::Win32::Foundation::WAIT_OBJECT_0
            } else {
                false
            }
        };
        if ready {
            submit_read_back(&job.buffer, &job.footprint);
        }
        drop(job);
        FENCE_BUSY.store(false, Ordering::Release);
    }
    // SAFETY: `ev` is valid and no longer used.
    unsafe {
        let _ = CloseHandle(ev);
    }
}

/// Copies downsampled rows out of a completed D3D12 readback buffer, unmaps
/// immediately, and dispatches encoding to the single background worker.
pub(crate) fn submit_read_back(
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let Some(tx) = ENCODE_TX.get() else {
        return;
    };
    if ENCODER_BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let f = footprint.Footprint;
    let Some(bpp) = format_bpp(f.Format) else {
        ENCODER_BUSY.store(false, Ordering::Release);
        return;
    };
    let src_w = f.Width;
    let src_h = f.Height;
    let Some(row_bytes) = (src_w as usize).checked_mul(bpp) else {
        ENCODER_BUSY.store(false, Ordering::Release);
        return;
    };
    let pitch = f.RowPitch as usize;
    if src_w == 0 || src_h == 0 || pitch < row_bytes {
        ENCODER_BUSY.store(false, Ordering::Release);
        return;
    }
    let max_w = LIVE_WIDTH.load(Ordering::Relaxed).clamp(480, 1280);
    let (dst_w, dst_h) = if src_w > max_w {
        let w = (max_w & !1).max(2);
        let h = (((src_h as u64 * w as u64) / src_w as u64) as u32 & !1).max(2);
        (w, h)
    } else {
        ((src_w & !1).max(2), (src_h & !1).max(2))
    };

    let Some(span) = (src_h as usize - 1)
        .checked_mul(pitch)
        .and_then(|o| o.checked_add(row_bytes))
    else {
        ENCODER_BUSY.store(false, Ordering::Release);
        return;
    };
    let base = footprint.Offset as usize;
    let Some(end) = base.checked_add(span) else {
        ENCODER_BUSY.store(false, Ordering::Release);
        return;
    };
    let range = D3D12_RANGE { Begin: base, End: end };
    let empty = D3D12_RANGE { Begin: 0, End: 0 };
    let mut data = std::ptr::null_mut();

    // SAFETY: the synchronous copy submission finished before this call; `end`
    // stays inside the allocation returned by `GetCopyableFootprints`.
    let rows = unsafe {
        if buffer.Map(0, Some(&range), Some(&mut data)).is_err() || data.is_null() {
            ENCODER_BUSY.store(false, Ordering::Release);
            return;
        }
        let src = std::slice::from_raw_parts(data.cast::<u8>(), end);
        let mut out = Vec::with_capacity(row_bytes * dst_h as usize);
        for dy in 0..dst_h as usize {
            let sy = (dy * src_h as usize) / dst_h as usize;
            let start = base + sy * pitch;
            out.extend_from_slice(&src[start..start + row_bytes]);
        }
        buffer.Unmap(0, Some(&empty));
        out
    };

    let job = RawFrame {
        src_width: src_w,
        src_height: src_h,
        dst_width: dst_w,
        dst_height: dst_h,
        row_bytes,
        format: f.Format,
        rows,
    };
    if tx.try_send(job).is_err() {
        ENCODER_BUSY.store(false, Ordering::Release);
    }
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let frac = (bits & 0x3ff) as u32;
    let f = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let v = (frac as f32) * 2.0f32.powi(-24);
            return if sign != 0 { -v } else { v };
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(f)
}

fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

struct NvencPipe {
    width: u32,
    height: u32,
    child: Child,
    stdin: ChildStdin,
}

impl NvencPipe {
    fn spawn(width: u32, height: u32, bitrate_kbps: u32) -> Option<Self> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
        let size = format!("{width}x{height}");
        let br = format!("{bitrate_kbps}k");
        let max_br = format!("{}k", bitrate_kbps.saturating_add(500));
        let buf = format!("{}k", (bitrate_kbps / 2).max(500));
        let mut child = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-s",
                &size,
                "-r",
                "60",
                "-i",
                "pipe:0",
                "-pix_fmt",
                "nv12",
                "-c:v",
                "h264_nvenc",
                "-profile:v",
                "baseline",
                "-preset",
                "p1",
                "-tune",
                "ull",
                "-zerolatency",
                "1",
                "-rc",
                "cbr",
                "-b:v",
                &br,
                "-maxrate",
                &max_br,
                "-bufsize",
                &buf,
                "-bf",
                "0",
                "-g",
                "45",
                "-forced-idr",
                "1",
                "-aud",
                "1",
                "-flush_packets",
                "1",
                "-f",
                "h264",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS)
            .spawn()
            .ok()?;

        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        tracing::info!(width, height, bitrate_kbps, "remote_play: started ffmpeg h264_nvenc pipe (HIGH_PRIORITY)");
        let _ = std::thread::Builder::new()
            .name("remote-play-h264-out".into())
            .spawn(move || {
                boost_current_thread();
                h264_reader_loop(stdout);
            });

        Some(Self {
            width,
            height,
            child,
            stdin,
        })
    }

    fn stop(mut self) {
        drop(self.stdin);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Checks whether an Annex-B H.264 Access Unit contains an IDR slice (NAL type 5).
fn is_h264_keyframe(au: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 {
            if au[i + 2] == 1 {
                if (au[i + 3] & 0x1f) == 5 {
                    return true;
                }
                i += 4;
                continue;
            }
            if au[i + 2] == 0 && au[i + 3] == 1 && i + 4 < au.len() {
                if (au[i + 4] & 0x1f) == 5 {
                    return true;
                }
                i += 5;
                continue;
            }
        }
        i += 1;
    }
    false
}

/// Finds the next H.264 Access Unit Delimiter (`00 00 00 01 09`) starting at `from`.
fn find_aud(buf: &[u8], from: usize) -> Option<usize> {
    if buf.len() < from + 5 {
        return None;
    }
    buf[from..]
        .windows(5)
        .position(|w| w == [0, 0, 0, 1, 9])
        .map(|p| from + p)
}

fn h264_reader_loop(mut stdout: std::process::ChildStdout) {
    let mut acc = Vec::<u8>::with_capacity(256 * 1024);
    let mut chunk = [0u8; 32 * 1024];
    loop {
        let n = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        acc.extend_from_slice(&chunk[..n]);
        while let Some(first) = find_aud(&acc, 0) {
            if first > 0 {
                acc.drain(..first);
            }
            let Some(next) = find_aud(&acc, 5) else {
                break;
            };
            let au: Vec<u8> = acc.drain(..next).collect();
            let is_key = is_h264_keyframe(&au);
            let (lock, cv) = h264_store();
            if let Ok(mut slot) = lock.lock() {
                slot.seq = slot.seq.wrapping_add(1);
                slot.is_key = is_key;
                slot.au = Arc::new(au);
                cv.notify_all();
            }
        }
        if acc.len() > 2 * 1024 * 1024 {
            acc.clear();
        }
    }
}

fn encoder_loop(rx: mpsc::Receiver<RawFrame>, bitrate_kbps: u32) {
    let mut rgb = Vec::<u8>::new();
    let mut jpeg = Vec::<u8>::with_capacity(96 * 1024);
    let mut nvenc: Option<NvencPipe> = None;

    while let Ok(job) = rx.recv() {
        let _ = job.src_height;
        let dw = job.dst_width as usize;
        let dh = job.dst_height as usize;
        let sw = job.src_width as usize;
        rgb.clear();
        rgb.resize(dw * dh * 3, 0);

        for dy in 0..dh {
            let src_row = &job.rows[dy * job.row_bytes..(dy + 1) * job.row_bytes];
            let dst_row = &mut rgb[dy * dw * 3..(dy + 1) * dw * 3];
            match job.format {
                DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => {
                    for dx in 0..dw {
                        let sx = (dx * sw) / dw;
                        let o = sx * 4;
                        let d = dx * 3;
                        dst_row[d] = src_row[o];
                        dst_row[d + 1] = src_row[o + 1];
                        dst_row[d + 2] = src_row[o + 2];
                    }
                }
                DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
                    for dx in 0..dw {
                        let sx = (dx * sw) / dw;
                        let o = sx * 4;
                        let d = dx * 3;
                        dst_row[d] = src_row[o + 2];
                        dst_row[d + 1] = src_row[o + 1];
                        dst_row[d + 2] = src_row[o];
                    }
                }
                DXGI_FORMAT_R10G10B10A2_UNORM => {
                    for dx in 0..dw {
                        let sx = (dx * sw) / dw;
                        let o = sx * 4;
                        let v = u32::from_le_bytes([
                            src_row[o],
                            src_row[o + 1],
                            src_row[o + 2],
                            src_row[o + 3],
                        ]);
                        let c = |sh: u32| ((((v >> sh) & 0x3ff) * 255 + 511) / 1023) as u8;
                        let d = dx * 3;
                        dst_row[d] = c(0);
                        dst_row[d + 1] = c(10);
                        dst_row[d + 2] = c(20);
                    }
                }
                DXGI_FORMAT_R16G16B16A16_FLOAT => {
                    for dx in 0..dw {
                        let sx = (dx * sw) / dw;
                        let o = sx * 8;
                        let d = dx * 3;
                        dst_row[d] = linear_to_srgb_u8(half_to_f32(u16::from_le_bytes([
                            src_row[o],
                            src_row[o + 1],
                        ])));
                        dst_row[d + 1] = linear_to_srgb_u8(half_to_f32(u16::from_le_bytes([
                            src_row[o + 2],
                            src_row[o + 3],
                        ])));
                        dst_row[d + 2] = linear_to_srgb_u8(half_to_f32(u16::from_le_bytes([
                            src_row[o + 4],
                            src_row[o + 5],
                        ])));
                    }
                }
                _ => {}
            }
        }

        let now = now_ms();
        let want_h264 = {
            let t = LAST_H264_MS.load(Ordering::Relaxed);
            t != 0 && now.saturating_sub(t) <= 15_000
        };
        let want_mjpeg = {
            let t = LAST_MJPEG_MS.load(Ordering::Relaxed);
            t != 0 && now.saturating_sub(t) <= 15_000
        };

        if want_h264 {
            let need_respawn = match &nvenc {
                Some(p) => p.width != job.dst_width || p.height != job.dst_height,
                None => true,
            };
            if need_respawn {
                if let Some(old) = nvenc.take() {
                    old.stop();
                }
                nvenc = NvencPipe::spawn(job.dst_width, job.dst_height, bitrate_kbps);
            }
            if let Some(pipe) = &mut nvenc {
                if pipe.stdin.write_all(&rgb).is_err() || pipe.stdin.flush().is_err() {
                    if let Some(old) = nvenc.take() {
                        old.stop();
                    }
                }
            }
        } else if let Some(old) = nvenc.take() {
            old.stop();
        }

        if want_mjpeg || !want_h264 {
            jpeg.clear();
            let quality = LIVE_QUALITY.load(Ordering::Relaxed).clamp(30, 90);
            let encoder = jpeg_encoder::Encoder::new(&mut jpeg, quality);
            if encoder
                .encode(
                    &rgb,
                    job.dst_width as u16,
                    job.dst_height as u16,
                    jpeg_encoder::ColorType::Rgb,
                )
                .is_ok()
            {
                let (lock, cv) = frame_store();
                if let Ok(mut slot) = lock.lock() {
                    slot.seq = slot.seq.wrapping_add(1);
                    slot.jpeg = Arc::new(jpeg.clone());
                    cv.notify_all();
                }
            }
        }

        ENCODER_BUSY.store(false, Ordering::Release);
    }

    if let Some(old) = nvenc {
        old.stop();
    }
}

fn touch_viewer() {
    LAST_VIEWER_MS.store(now_ms().max(1), Ordering::Relaxed);
}

fn touch_mjpeg() {
    let t = now_ms().max(1);
    LAST_VIEWER_MS.store(t, Ordering::Relaxed);
    LAST_MJPEG_MS.store(t, Ordering::Relaxed);
}

fn touch_h264() {
    let t = now_ms().max(1);
    LAST_VIEWER_MS.store(t, Ordering::Relaxed);
    LAST_H264_MS.store(t, Ordering::Relaxed);
}

fn check_pin(target: &str) -> bool {
    let expected = config().pin.as_str();
    let Some((_, query)) = target.split_once('?') else {
        return false;
    };
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "pin"
            && v == expected
        {
            return true;
        }
    }
    false
}

/// Minimal RFC 3174 SHA-1 for RFC 6455 WebSocket `Sec-WebSocket-Accept`.
fn sha1(input: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, &word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn ws_write_frame(w: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut hdr = [0u8; 10];
    hdr[0] = 0x80 | (opcode & 0x0f);
    let hdr_len = if payload.len() < 126 {
        hdr[1] = payload.len() as u8;
        2
    } else if payload.len() <= 65535 {
        hdr[1] = 126;
        hdr[2..4].copy_from_slice(&(payload.len() as u16).to_be_bytes());
        4
    } else {
        hdr[1] = 127;
        hdr[2..10].copy_from_slice(&(payload.len() as u64).to_be_bytes());
        10
    };
    w.write_all(&hdr[..hdr_len])?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    w.flush()
}

fn ws_read_frame<R: Read>(r: &mut R) -> Option<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h).ok()?;
    let opcode = h[0] & 0x0f;
    let masked = (h[1] & 0x80) != 0;
    let mut len = (h[1] & 0x7f) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b).ok()?;
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).ok()?;
        len = u64::from_be_bytes(b) as usize;
    }
    if len > 4096 {
        return None;
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload).ok()?;
    }
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    }
    Some((opcode, payload))
}

fn handle_ws(mut reader: BufReader<TcpStream>, writer: TcpStream, ws_key: &str) {
    let mut accept_in = String::with_capacity(ws_key.len() + 36);
    accept_in.push_str(ws_key.trim());
    accept_in.push_str("258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let accept = base64_encode(&sha1(accept_in.as_bytes()));

    let writer_arc = Arc::new(Mutex::new(writer));
    {
        let mut w = writer_arc.lock().unwrap_or_else(|e| e.into_inner());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if w.write_all(resp.as_bytes()).is_err() || w.flush().is_err() {
            return;
        }
    }

    let alive = Arc::new(AtomicBool::new(true));
    let alive_tx = Arc::clone(&alive);
    let writer_tx = Arc::clone(&writer_arc);

    // Video sender thread: waits for H.264 Access Units and pushes binary frames.
    let _ = std::thread::Builder::new()
        .name("remote-play-ws-tx".into())
        .spawn(move || {
            boost_current_thread();
            let (lock, cv) = h264_store();
            let mut last_seq = 0u64;
            let mut got_key = false;
            let mut last_sent = Instant::now();
            let mut packet = Vec::<u8>::with_capacity(64 * 1024);

            while alive_tx.load(Ordering::Acquire) {
                touch_h264();
                let (seq, is_key, au) = {
                    let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.seq == last_seq {
                        let (s, _) = cv
                            .wait_timeout(slot, Duration::from_millis(500))
                            .unwrap_or_else(|e| e.into_inner());
                        slot = s;
                    }
                    (slot.seq, slot.is_key, Arc::clone(&slot.au))
                };
                if seq == last_seq || au.is_empty() {
                    if last_sent.elapsed() >= Duration::from_secs(2) {
                        last_sent = Instant::now();
                        let mut w = writer_tx.lock().unwrap_or_else(|e| e.into_inner());
                        if ws_write_frame(&mut w, 0x9, &[]).is_err() {
                            break;
                        }
                    }
                    continue;
                }
                last_seq = seq;
                if !got_key {
                    if !is_key {
                        continue;
                    }
                    got_key = true;
                }
                packet.clear();
                packet.push(u8::from(is_key));
                packet.extend_from_slice(&au);
                last_sent = Instant::now();
                let mut w = writer_tx.lock().unwrap_or_else(|e| e.into_inner());
                if ws_write_frame(&mut w, 0x2, &packet).is_err() {
                    break;
                }
            }
            alive_tx.store(false, Ordering::Release);
        });

    // Input receiver loop on this thread: instant gamepad updates over WS.
    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(60)));
    while alive.load(Ordering::Acquire) {
        let Some((opcode, payload)) = ws_read_frame(&mut reader) else {
            break;
        };
        touch_h264();
        match opcode {
            0x1 => {
                if let Ok(text) = std::str::from_utf8(&payload) {
                    let t = text.trim();
                    if t == "f4" {
                        if let Some(cb) = INPUT_HANDLER.get() {
                            cb(0x800 | 0x100, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                            std::thread::sleep(Duration::from_millis(120));
                            cb(0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                        }
                    } else if let Some(q) = t.strip_prefix("qual:") {
                        apply_quality(q);
                    } else {
                        apply_input_csv(t);
                    }
                }
            }
            0x8 => break,
            0x9 => {
                let mut w = writer_arc.lock().unwrap_or_else(|e| e.into_inner());
                let _ = ws_write_frame(&mut w, 0xA, &payload);
            }
            _ => {}
        }
    }
    alive.store(false, Ordering::Release);
}

fn apply_quality(mode: &str) {
    match mode.trim() {
        "fast" => {
            LIVE_WIDTH.store(854, Ordering::Relaxed);
            LIVE_QUALITY.store(55, Ordering::Relaxed);
            LIVE_INTERVAL_MS.store(16, Ordering::Relaxed);
        }
        "med" => {
            LIVE_WIDTH.store(960, Ordering::Relaxed);
            LIVE_QUALITY.store(62, Ordering::Relaxed);
            LIVE_INTERVAL_MS.store(16, Ordering::Relaxed);
        }
        "hd" => {
            LIVE_WIDTH.store(1280, Ordering::Relaxed);
            LIVE_QUALITY.store(68, Ordering::Relaxed);
            LIVE_INTERVAL_MS.store(16, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Handles one TCP connection with HTTP/1.1 Keep-Alive and `/ws` WebSocket upgrade.
fn handle_client(stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);

    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let trimmed_req = request_line.trim();
        if trimmed_req.is_empty() {
            return;
        }
        let mut parts = trimmed_req.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("/");
        let path = target.split('?').next().unwrap_or("/");

        let mut content_len = 0usize;
        let mut want_close = false;
        let mut ws_key = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse::<usize>().unwrap_or(0).min(1024);
                } else if k.eq_ignore_ascii_case("connection")
                    && v.to_ascii_lowercase().contains("close")
                {
                    want_close = true;
                } else if k.eq_ignore_ascii_case("sec-websocket-key") {
                    ws_key = v.trim().to_string();
                }
            }
        }

        if method == "GET" && path == "/ws" {
            if !check_pin(target) || ws_key.is_empty() {
                let _ = write!(
                    writer,
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nbad pin\r\n"
                );
                return;
            }
            handle_ws(reader, writer, &ws_key);
            return;
        }

        let mut body = vec![0u8; content_len];
        if content_len > 0 && reader.read_exact(&mut body).is_err() {
            return;
        }

        let conn_hdr = if want_close { "close" } else { "keep-alive" };

        match (method, path) {
            ("GET", "/ping") => {
                if write!(
                    writer,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: {conn_hdr}\r\n\r\nok"
                )
                .is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            ("GET", "/") => {
                let html = INDEX_HTML.as_bytes();
                if write!(
                    writer,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n",
                    html.len()
                )
                .is_err()
                    || writer.write_all(html).is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            ("GET", "/frame.jpg") => {
                if !check_pin(target) {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: {conn_hdr}\r\n\r\nbad pin\r\n"
                    );
                    let _ = writer.flush();
                    if want_close {
                        return;
                    }
                    continue;
                }
                touch_mjpeg();
                let (lock, cv) = frame_store();
                let jpeg = {
                    let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.jpeg.is_empty() {
                        let (s, _) = cv
                            .wait_timeout(slot, Duration::from_millis(2000))
                            .unwrap_or_else(|e| e.into_inner());
                        slot = s;
                    }
                    Arc::clone(&slot.jpeg)
                };
                if jpeg.is_empty() {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 10\r\nConnection: {conn_hdr}\r\n\r\nno frame\r\n"
                    );
                    let _ = writer.flush();
                    if want_close {
                        return;
                    }
                    continue;
                }
                if write!(
                    writer,
                    "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n",
                    jpeg.len()
                )
                .is_err()
                    || writer.write_all(&jpeg).is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            ("GET", "/stream") => {
                if !check_pin(target) {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nbad pin\r\n"
                    );
                    return;
                }
                touch_mjpeg();
                let header = "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nCache-Control: no-store, no-cache\r\nPragma: no-cache\r\nConnection: close\r\n\r\n";
                if writer.write_all(header.as_bytes()).is_err() {
                    return;
                }
                let (lock, cv) = frame_store();
                let mut last_seq = 0u64;
                let mut last_sent = Instant::now();
                loop {
                    touch_mjpeg();
                    let (seq, jpeg) = {
                        let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.seq == last_seq {
                            let (s, _) = cv
                                .wait_timeout(slot, Duration::from_millis(500))
                                .unwrap_or_else(|e| e.into_inner());
                            slot = s;
                        }
                        (slot.seq, Arc::clone(&slot.jpeg))
                    };
                    if jpeg.is_empty() {
                        continue;
                    }
                    let is_new = seq != last_seq;
                    let keepalive = !is_new && last_sent.elapsed() >= Duration::from_secs(2);
                    if !is_new && !keepalive {
                        continue;
                    }
                    last_seq = seq;
                    last_sent = Instant::now();
                    if write!(
                        writer,
                        "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        jpeg.len()
                    )
                    .is_err()
                    {
                        return;
                    }
                    if writer.write_all(&jpeg).is_err() || writer.write_all(b"\r\n").is_err() {
                        return;
                    }
                    if writer.flush().is_err() {
                        return;
                    }
                }
            }
            ("POST", "/input") => {
                if !check_pin(target) {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: {conn_hdr}\r\n\r\nbad pin\r\n"
                    );
                    let _ = writer.flush();
                    if want_close {
                        return;
                    }
                    continue;
                }
                touch_viewer();
                if let Ok(s) = std::str::from_utf8(&body) {
                    apply_input_csv(s);
                }
                if write!(
                    writer,
                    "HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n"
                )
                .is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            ("POST", "/action") => {
                if !check_pin(target) {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: {conn_hdr}\r\n\r\nbad pin\r\n"
                    );
                    let _ = writer.flush();
                    if want_close {
                        return;
                    }
                    continue;
                }
                touch_viewer();
                if let Ok(s) = std::str::from_utf8(&body) {
                    if s.trim() == "f4" {
                        if let Some(cb) = INPUT_HANDLER.get() {
                            cb(0x800 | 0x100, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                            std::thread::sleep(Duration::from_millis(120));
                            cb(0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                        }
                    }
                }
                if write!(
                    writer,
                    "HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n"
                )
                .is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            ("POST", "/quality") => {
                if !check_pin(target) {
                    let _ = write!(
                        writer,
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: {conn_hdr}\r\n\r\nbad pin\r\n"
                    );
                    let _ = writer.flush();
                    if want_close {
                        return;
                    }
                    continue;
                }
                touch_viewer();
                if let Ok(s) = std::str::from_utf8(&body) {
                    apply_quality(s);
                }
                if write!(
                    writer,
                    "HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n"
                )
                .is_err()
                {
                    return;
                }
                let _ = writer.flush();
            }
            _ => {
                let _ = write!(
                    writer,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: {conn_hdr}\r\n\r\nnot found"
                );
                let _ = writer.flush();
            }
        }

        if want_close {
            return;
        }
    }
}

fn apply_input_csv(csv: &str) {
    let mut it = csv.trim().split(',');
    let buttons = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let lx = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let ly = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let rx = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let ry = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let lt = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let rt = it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    if let Some(cb) = INPUT_HANDLER.get() {
        cb(buttons, lx, ly, rx, ry, lt, rt);
    }
}

const INDEX_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
<title>Lucias Remote Play</title>
<style>
  *{box-sizing:border-box;-webkit-touch-callout:none;-webkit-user-select:none;user-select:none;touch-action:none}
  html,body{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:#000;color:#fff;font-family:-apple-system,system-ui,sans-serif}
  #stage{position:fixed;inset:0;display:flex;align-items:center;justify-content:center;background:#000}
  #canvas,#video{width:100%;height:100%;object-fit:contain;pointer-events:none;background:#000}
  #video{display:none}
  #topbar{position:fixed;top:max(6px,env(safe-area-inset-top));left:50%;transform:translateX(-50%);display:flex;gap:6px;align-items:center;z-index:30;background:rgba(15,15,20,.65);backdrop-filter:blur(8px);padding:4px 10px;border-radius:999px;border:1px solid rgba(255,255,255,.15);font-size:12px}
  .tb{background:rgba(255,255,255,.12);color:#fff;border:0;border-radius:999px;padding:4px 9px;font-size:12px;font-weight:600}
  .tb:active{background:rgba(255,255,255,.32)}
  #status{opacity:.85;font-variant-numeric:tabular-nums;white-space:nowrap}
  #hud{position:fixed;inset:0;z-index:20;pointer-events:none}
  #hud.hidden{display:none}
  .pad{position:fixed;pointer-events:auto}
  .stick{width:124px;height:124px;border-radius:50%;background:rgba(255,255,255,.10);border:2px solid rgba(255,255,255,.26);display:flex;align-items:center;justify-content:center}
  .nub{width:52px;height:52px;border-radius:50%;background:rgba(255,255,255,.45);border:2px solid rgba(255,255,255,.8);transform:translate(0,0);pointer-events:none}
  #ls{left:max(18px,env(safe-area-inset-left));bottom:max(22px,env(safe-area-inset-bottom))}
  #rs{right:max(150px,calc(env(safe-area-inset-right) + 132px));bottom:max(18px,env(safe-area-inset-bottom));width:110px;height:110px}
  .btn{position:fixed;pointer-events:auto;border-radius:50%;display:flex;align-items:center;justify-content:center;font-weight:700;font-size:16px;color:#fff;background:rgba(255,255,255,.14);border:2px solid rgba(255,255,255,.32)}
  .btn.on{background:rgba(255,255,255,.45);transform:scale(.94)}
  .abxy{width:50px;height:50px}
  #bA{right:max(54px,calc(env(safe-area-inset-right) + 46px));bottom:max(22px,env(safe-area-inset-bottom));border-color:#34c759;color:#7dff9b}
  #bB{right:max(8px,env(safe-area-inset-right));bottom:max(68px,calc(env(safe-area-inset-bottom) + 46px));border-color:#ff3b30;color:#ff8a84}
  #bX{right:max(100px,calc(env(safe-area-inset-right) + 92px));bottom:max(68px,calc(env(safe-area-inset-bottom) + 46px));border-color:#0a84ff;color:#7cc0ff}
  #bY{right:max(54px,calc(env(safe-area-inset-right) + 46px));bottom:max(114px,calc(env(safe-area-inset-bottom) + 92px));border-color:#ffd60a;color:#ffe97a}
  .sh{width:64px;height:34px;border-radius:12px;font-size:13px}
  #bLT{left:max(16px,env(safe-area-inset-left));top:max(14px,env(safe-area-inset-top))}
  #bLB{left:max(88px,calc(env(safe-area-inset-left) + 72px));top:max(14px,env(safe-area-inset-top))}
  #bRT{right:max(16px,env(safe-area-inset-right));top:max(14px,env(safe-area-inset-top))}
  #bRB{right:max(88px,calc(env(safe-area-inset-right) + 72px));top:max(14px,env(safe-area-inset-top))}
  .sm{width:46px;height:30px;border-radius:10px;font-size:11px}
  #bVIEW{left:calc(50% - 54px);bottom:max(14px,env(safe-area-inset-bottom))}
  #bMENU{left:calc(50% + 8px);bottom:max(14px,env(safe-area-inset-bottom))}
  #bL3{left:max(152px,calc(env(safe-area-inset-left) + 134px));bottom:max(22px,env(safe-area-inset-bottom))}
  #bR3{right:max(182px,calc(env(safe-area-inset-right) + 164px));bottom:max(134px,calc(env(safe-area-inset-bottom) + 112px))}
  .dp{width:38px;height:38px;border-radius:10px;font-size:14px}
  #bUP{left:max(54px,calc(env(safe-area-inset-left) + 38px));top:max(62px,calc(env(safe-area-inset-top) + 48px))}
  #bDN{left:max(54px,calc(env(safe-area-inset-left) + 38px));top:max(134px,calc(env(safe-area-inset-top) + 120px))}
  #bLF{left:max(16px,env(safe-area-inset-left));top:max(98px,calc(env(safe-area-inset-top) + 84px))}
  #bRG{left:max(92px,calc(env(safe-area-inset-left) + 76px));top:max(98px,calc(env(safe-area-inset-top) + 84px))}
  #pinbox{position:fixed;inset:0;z-index:50;background:rgba(0,0,0,.92);display:flex;align-items:center;justify-content:center}
  #pincard{background:#161820;border:1px solid rgba(255,255,255,.15);border-radius:16px;padding:24px;width:min(320px,90vw);text-align:center}
  #pincard input{width:100%;font-size:24px;text-align:center;letter-spacing:6px;padding:10px;border-radius:10px;border:1px solid #444;background:#0d0e13;color:#fff;margin:12px 0}
  #pincard button{width:100%;padding:12px;border-radius:10px;border:0;background:#0a84ff;color:#fff;font-weight:700;font-size:16px}
</style>
</head>
<body>
<div id="stage">
  <canvas id="canvas"></canvas>
  <img id="video" alt="">
</div>
<div id="topbar">
  <span id="status">Connecting...</span>
  <button class="tb" id="btnQual">720p H.264</button>
  <button class="tb" id="btnF4">F4</button>
  <button class="tb" id="btnHud">HUD</button>
  <button class="tb" id="btnRe">Reload</button>
</div>
<div id="hud">
  <div class="pad stick" id="ls"><div class="nub" id="lsn"></div></div>
  <div class="pad stick" id="rs"><div class="nub" id="rsn"></div></div>
  <div class="btn abxy" id="bA" data-bit="4">A</div>
  <div class="btn abxy" id="bB" data-bit="8">B</div>
  <div class="btn abxy" id="bX" data-bit="16">X</div>
  <div class="btn abxy" id="bY" data-bit="32">Y</div>
  <div class="btn sh" id="bLT" data-trig="lt">LT</div>
  <div class="btn sh" id="bLB" data-bit="1024">LB</div>
  <div class="btn sh" id="bRT" data-trig="rt">RT</div>
  <div class="btn sh" id="bRB" data-bit="2048">RB</div>
  <div class="btn sm" id="bVIEW" data-bit="2">VIEW</div>
  <div class="btn sm" id="bMENU" data-bit="1">MENU</div>
  <div class="btn sm" id="bL3" data-bit="4096">L3</div>
  <div class="btn sm" id="bR3" data-bit="8192">R3</div>
  <div class="btn dp" id="bUP" data-bit="64">&#9650;</div>
  <div class="btn dp" id="bDN" data-bit="128">&#9660;</div>
  <div class="btn dp" id="bLF" data-bit="256">&#9664;</div>
  <div class="btn dp" id="bRG" data-bit="512">&#9654;</div>
</div>
<div id="pinbox" style="display:none">
  <div id="pincard">
    <h3 style="margin:0 0 6px">Lucias Remote Play</h3>
    <div style="opacity:.7;font-size:13px">Enter 6-digit PIN</div>
    <input id="pinin" inputmode="numeric" maxlength="12" autocomplete="off">
    <button id="pingo">Connect</button>
  </div>
</div>
<script>
const qs = new URLSearchParams(location.search);
let pin = qs.get('pin') || localStorage.getItem('lucias_pin') || '';
const canvas = document.getElementById('canvas');
const ctx = canvas.getContext('2d', { alpha: false });
const video = document.getElementById('video');
const statusEl = document.getElementById('status');
const pinbox = document.getElementById('pinbox');
const pinin = document.getElementById('pinin');

let ws = null, decoder = null, gotKey = false, frameCount = 0, tsUs = 0, useMjpeg = false;

setInterval(() => {
  if (!useMjpeg && ws && ws.readyState === 1) {
    statusEl.textContent = `H.264 ${frameCount} fps`;
    frameCount = 0;
  }
}, 1000);

function startMjpeg() {
  useMjpeg = true;
  canvas.style.display = 'none';
  video.style.display = 'block';
  statusEl.textContent = 'MJPEG';
  video.src = '/stream?pin=' + encodeURIComponent(pin) + '&t=' + Date.now();
}
video.onerror = () => {
  if (useMjpeg && pin) setTimeout(startMjpeg, 1200);
};

function initDecoder() {
  if (decoder) { try { decoder.close(); } catch {} decoder = null; }
  gotKey = false;
  decoder = new VideoDecoder({
    output: (frame) => {
      if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
        canvas.width = frame.displayWidth;
        canvas.height = frame.displayHeight;
      }
      ctx.drawImage(frame, 0, 0, canvas.width, canvas.height);
      frame.close();
      frameCount++;
    },
    error: () => {
      gotKey = false;
      try { initDecoder(); } catch { startMjpeg(); }
    }
  });
  decoder.configure({
    codec: 'avc1.42C01F',
    optimizeForLatency: true,
    hardwareAcceleration: 'prefer-hardware'
  });
}

function startStream() {
  localStorage.setItem('lucias_pin', pin);
  pinbox.style.display = 'none';
  if (typeof VideoDecoder === 'undefined') {
    startMjpeg();
    return;
  }
  useMjpeg = false;
  canvas.style.display = 'block';
  video.style.display = 'none';
  statusEl.textContent = 'H.264...';
  if (ws) { ws.onclose = null; ws.onmessage = null; try { ws.close(); } catch {} ws = null; }
  try { initDecoder(); } catch { startMjpeg(); return; }

  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  ws = new WebSocket(`${proto}//${location.host}/ws?pin=${encodeURIComponent(pin)}`);
  ws.binaryType = 'arraybuffer';
  ws.onopen = () => { statusEl.textContent = 'H.264 live'; };
  ws.onmessage = (ev) => {
    if (!(ev.data instanceof ArrayBuffer) || ev.data.byteLength < 6) return;
    const u8 = new Uint8Array(ev.data);
    const isKey = u8[0] === 1;
    if (!gotKey) {
      if (!isKey) return;
      gotKey = true;
    }
    if (decoder && decoder.state === 'configured') {
      // Drop delta frames if decoder queue builds up to keep latency minimal.
      if (!isKey && decoder.decodeQueueSize > 2) return;
      tsUs += 33333;
      try {
        decoder.decode(new EncodedVideoChunk({
          type: isKey ? 'key' : 'delta',
          timestamp: tsUs,
          data: u8.subarray(1)
        }));
      } catch {
        gotKey = false;
      }
    }
  };
  ws.onclose = () => {
    if (!useMjpeg && pin) {
      statusEl.textContent = 'Reconnecting...';
      setTimeout(startStream, 1000);
    }
  };
}

if (pin) { startStream(); } else { pinbox.style.display = 'flex'; }
document.getElementById('pingo').onclick = () => {
  pin = pinin.value.trim();
  if (pin) startStream();
};
document.getElementById('btnRe').onclick = () => { if (pin) startStream(); };
document.getElementById('btnHud').onclick = () => document.getElementById('hud').classList.toggle('hidden');
document.getElementById('btnF4').onclick = () => {
  if (!pin) return;
  if (ws && ws.readyState === 1) ws.send('f4');
  else fetch('/action?pin=' + encodeURIComponent(pin), { method: 'POST', body: 'f4' }).catch(()=>{});
};

const quals = [['hd','720p H.264'], ['med','540p H.264'], ['fast','480p H.264']];
let qIdx = 0;
const btnQual = document.getElementById('btnQual');
btnQual.onclick = () => {
  qIdx = (qIdx + 1) % quals.length;
  btnQual.textContent = quals[qIdx][1];
  if (!pin) return;
  if (ws && ws.readyState === 1) ws.send('qual:' + quals[qIdx][0]);
  else fetch('/quality?pin=' + encodeURIComponent(pin), { method: 'POST', body: quals[qIdx][0] }).catch(()=>{});
};

const st = { buttons: 0, lx: 0, ly: 0, rx: 0, ry: 0, lt: 0, rt: 0 };
let dirty = false, lastSent = 0, lastBody = '';

function buildState() {
  const gp = pollHardwareGamepad();
  return gp ? {
    buttons: st.buttons | gp.buttons,
    lx: st.lx || gp.lx, ly: st.ly || gp.ly,
    rx: st.rx || gp.rx, ry: st.ry || gp.ry,
    lt: Math.max(st.lt, gp.lt), rt: Math.max(st.rt, gp.rt)
  } : st;
}

function sendNow(force) {
  if (!pin) return;
  const cur = buildState();
  const body = `${cur.buttons},${cur.lx.toFixed(3)},${cur.ly.toFixed(3)},${cur.rx.toFixed(3)},${cur.ry.toFixed(3)},${cur.lt.toFixed(3)},${cur.rt.toFixed(3)}`;
  const now = performance.now();
  if (!force && body === lastBody && now - lastSent < 180) return;
  dirty = false;
  lastBody = body;
  lastSent = now;
  if (ws && ws.readyState === 1) {
    ws.send(body);
  } else {
    fetch('/input?pin=' + encodeURIComponent(pin), { method: 'POST', body, keepalive: true }).catch(()=>{});
  }
}

function bindButton(el) {
  const bit = Number(el.dataset.bit || 0);
  const trig = el.dataset.trig || '';
  const down = (e) => {
    e.preventDefault();
    el.classList.add('on');
    if (bit) st.buttons |= bit;
    if (trig === 'lt') st.lt = 1;
    if (trig === 'rt') st.rt = 1;
    sendNow(true);
  };
  const up = (e) => {
    e.preventDefault();
    el.classList.remove('on');
    if (bit) st.buttons &= ~bit;
    if (trig === 'lt') st.lt = 0;
    if (trig === 'rt') st.rt = 0;
    sendNow(true);
  };
  el.addEventListener('touchstart', down, { passive: false });
  el.addEventListener('touchend', up, { passive: false });
  el.addEventListener('touchcancel', up, { passive: false });
  el.addEventListener('mousedown', down);
  window.addEventListener('mouseup', () => { if (el.classList.contains('on')) up({ preventDefault(){} }); });
}
document.querySelectorAll('.btn').forEach(bindButton);

function bindStick(boxId, nubId, xk, yk) {
  const box = document.getElementById(boxId);
  const nub = document.getElementById(nubId);
  let tid = null;
  const update = (cx, cy) => {
    const r = box.getBoundingClientRect();
    const mx = r.left + r.width / 2, my = r.top + r.height / 2;
    const rad = r.width * 0.38;
    let dx = (cx - mx) / rad, dy = (cy - my) / rad;
    const mag = Math.hypot(dx, dy);
    if (mag > 1) { dx /= mag; dy /= mag; }
    nub.style.transform = `translate(${(dx * rad).toFixed(1)}px,${(dy * rad).toFixed(1)}px)`;
    st[xk] = Math.abs(dx) < 0.08 ? 0 : dx;
    st[yk] = Math.abs(dy) < 0.08 ? 0 : -dy;
    dirty = true;
    if (performance.now() - lastSent >= 16) sendNow(false);
  };
  const reset = () => {
    tid = null;
    nub.style.transform = 'translate(0,0)';
    st[xk] = 0; st[yk] = 0;
    sendNow(true);
  };
  box.addEventListener('touchstart', (e) => {
    e.preventDefault();
    if (tid !== null) return;
    const t = e.changedTouches[0];
    tid = t.identifier;
    update(t.clientX, t.clientY);
  }, { passive: false });
  box.addEventListener('touchmove', (e) => {
    e.preventDefault();
    for (const t of e.changedTouches) {
      if (t.identifier === tid) update(t.clientX, t.clientY);
    }
  }, { passive: false });
  const end = (e) => {
    for (const t of e.changedTouches) {
      if (t.identifier === tid) reset();
    }
  };
  box.addEventListener('touchend', end, { passive: false });
  box.addEventListener('touchcancel', end, { passive: false });
}
bindStick('ls', 'lsn', 'lx', 'ly');
bindStick('rs', 'rsn', 'rx', 'ry');

function pollHardwareGamepad() {
  const pads = navigator.getGamepads ? navigator.getGamepads() : [];
  const gp = pads && pads[0];
  if (!gp) return null;
  let b = 0;
  const p = (i) => gp.buttons[i] && gp.buttons[i].pressed;
  if (p(0)) b |= 4;
  if (p(1)) b |= 8;
  if (p(2)) b |= 16;
  if (p(3)) b |= 32;
  if (p(4)) b |= 1024;
  if (p(5)) b |= 2048;
  if (p(8)) b |= 2;
  if (p(9)) b |= 1;
  if (p(10)) b |= 4096;
  if (p(11)) b |= 8192;
  if (p(12)) b |= 64;
  if (p(13)) b |= 128;
  if (p(14)) b |= 256;
  if (p(15)) b |= 512;
  const dz = (v) => Math.abs(v || 0) < 0.08 ? 0 : v;
  return {
    buttons: b,
    lx: dz(gp.axes[0]), ly: -dz(gp.axes[1]),
    rx: dz(gp.axes[2]), ry: -dz(gp.axes[3]),
    lt: gp.buttons[6] ? gp.buttons[6].value : 0,
    rt: gp.buttons[7] ? gp.buttons[7].value : 0
  };
}

setInterval(() => {
  const cur = buildState();
  const active = cur.buttons || cur.lx || cur.ly || cur.rx || cur.ry || cur.lt || cur.rt;
  if (dirty || (active && performance.now() - lastSent > 180)) sendNow(false);
}, 16);
</script>
</body>
</html>
"#;
