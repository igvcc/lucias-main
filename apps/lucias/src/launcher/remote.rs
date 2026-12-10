//! Built-in Remote Play tunnel manager and offline SVG QR code generator for
//! the Lucia's GUI launcher.
//!
//! When the user enables Remote Play and launches the game, this module:
//! 1. Generates a random 6-digit PIN for the session.
//! 2. Ensures `%LOCALAPPDATA%\Lucias\tools\cloudflared.exe` is present
//!    (downloading the official user-space binary if missing — no admin/UAC).
//! 3. Spawns `cloudflared.exe tunnel --url http://127.0.0.1:<port> --no-autoupdate`
//!    and parses the `https://<random>.trycloudflare.com` URL from stderr.
//! 4. Renders a crisp offline SVG QR code encoding `https://<host>/?pin=<PIN>`
//!    so the player can scan it straight from iPhone Camera.
//! 5. Stops the tunnel automatically when the game is stopped, Remote Play is
//!    toggled off, or the launcher window closes.

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use qrcode::{Color, QrCode};
use serde::Serialize;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CLOUDFLARED_URL: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";

#[derive(Debug, Clone, Serialize)]
pub struct RemotePlayInfo {
    pub enabled: bool,
    pub active: bool,
    pub status: String,
    pub url: Option<String>,
    pub pin: Option<String>,
    pub qr_svg: Option<String>,
}

struct Session {
    active: bool,
    status: String,
    url: Option<String>,
    pin: Option<String>,
    qr_svg: Option<String>,
    child: Option<Child>,
    generation: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            active: false,
            status: "Off".to_owned(),
            url: None,
            pin: None,
            qr_svg: None,
            child: None,
            generation: 0,
        }
    }
}

static SESSION: OnceLock<Mutex<Session>> = OnceLock::new();

fn session() -> &'static Mutex<Session> {
    SESSION.get_or_init(|| Mutex::new(Session::default()))
}

/// Generates a fresh 6-digit numeric PIN for a Remote Play session.
pub fn generate_pin() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let pid = std::process::id();
    let code = (nanos ^ pid.wrapping_mul(2_654_435_761)) % 900_000 + 100_000;
    format!("{code:06}")
}

/// Returns the current Remote Play status snapshot for the launcher UI.
pub fn snapshot(enabled: bool) -> RemotePlayInfo {
    let g = session().lock().unwrap_or_else(|e| e.into_inner());
    RemotePlayInfo {
        enabled,
        active: g.active,
        status: if !enabled && !g.active {
            "Off".to_owned()
        } else {
            g.status.clone()
        },
        url: g.url.clone(),
        pin: g.pin.clone(),
        qr_svg: g.qr_svg.clone(),
    }
}

/// Starts (or restarts) a Cloudflare Quick Tunnel pointing strictly at
/// `http://127.0.0.1:<port>` for the given session `pin`.
pub fn start_session(port: u16, pin: String) {
    let epoch = {
        let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut old) = g.child.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        g.generation = g.generation.wrapping_add(1);
        g.active = true;
        g.status = "Starting tunnel...".to_owned();
        g.url = None;
        g.pin = Some(pin.clone());
        g.qr_svg = None;
        g.generation
    };

    let _ = std::thread::Builder::new()
        .name("launcher-remote-tunnel".into())
        .spawn(move || run_tunnel(epoch, port, pin));
}

/// Stops any active Cloudflare Quick Tunnel and clears the session state.
pub fn stop_session() {
    let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
    g.generation = g.generation.wrapping_add(1);
    if let Some(mut old) = g.child.take() {
        let _ = old.kill();
        let _ = old.wait();
    }
    g.active = false;
    g.status = "Off".to_owned();
    g.url = None;
    g.pin = None;
    g.qr_svg = None;
}

fn cloudflared_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Lucias").join("tools").join("cloudflared.exe")
}

fn ensure_cloudflared(epoch: u64) -> Result<PathBuf, String> {
    let path = cloudflared_path();
    if path.is_file() {
        return Ok(path);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    {
        let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
        if g.generation != epoch {
            return Err("cancelled".to_owned());
        }
        g.status = "Downloading cloudflared...".to_owned();
    }
    let ps = format!(
        "Invoke-WebRequest -UseBasicParsing -Uri '{CLOUDFLARED_URL}' -OutFile '{}'",
        path.to_string_lossy().replace('\'', "''")
    );
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Failed to download cloudflared: {e}"))?;
    if !status.success() || !path.is_file() {
        return Err("Could not download cloudflared.exe".to_owned());
    }
    Ok(path)
}

fn run_tunnel(epoch: u64, port: u16, pin: String) {
    let bin = match ensure_cloudflared(epoch) {
        Ok(p) => p,
        Err(err) => {
            let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
            if g.generation == epoch {
                g.active = false;
                g.status = format!("Error: {err}");
            }
            return;
        }
    };

    {
        let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
        if g.generation != epoch {
            return;
        }
        g.status = "Connecting tunnel...".to_owned();
    }

    let mut child = match Command::new(&bin)
        .args([
            "tunnel",
            "--url",
            &format!("http://127.0.0.1:{port}"),
            "--no-autoupdate",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
            if g.generation == epoch {
                g.active = false;
                g.status = format!("Error: {e}");
            }
            return;
        }
    };

    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        return;
    };

    {
        let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
        if g.generation != epoch {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        g.child = Some(child);
    }

    let mut reader = BufReader::new(stderr);
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if let Some(base_url) = extract_trycloudflare_url(&line) {
            let full_url = format!("{base_url}/?pin={pin}");
            let qr_svg = render_qr_svg(&full_url);
            let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
            if g.generation == epoch {
                g.status = "Live".to_owned();
                g.url = Some(full_url);
                g.qr_svg = qr_svg;
            }
        }
        line.clear();
    }

    // Tunnel exited (either killed or dropped).
    let mut g = session().lock().unwrap_or_else(|e| e.into_inner());
    if g.generation == epoch {
        g.active = false;
        g.child = None;
        if g.status != "Off" {
            g.status = "Tunnel stopped".to_owned();
        }
    }
}

fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|' || c == '"' || c == '\'')
        .unwrap_or(rest.len());
    let candidate = &rest[..end];
    if candidate.contains(".trycloudflare.com") {
        Some(candidate.trim_end_matches('/').to_owned())
    } else {
        None
    }
}

/// Renders a crisp, offline SVG QR code (with quiet zone) directly from `data`.
fn render_qr_svg(data: &str) -> Option<String> {
    let code = QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let mut path = String::with_capacity(width * width * 6);
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == Color::Dark {
                let px = x + quiet;
                let py = y + quiet;
                path.push_str(&format!("M{px},{py}h1v1h-1z"));
            }
        }
    }
    Some(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {total} {total}' shape-rendering='crispEdges'><rect width='{total}' height='{total}' fill='#ffffff'/><path d='{path}' fill='#0b0d14'/></svg>"
    ))
}
