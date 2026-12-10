//! Built-in native Windows launcher window (tao + wry WebView2) embedded inside
//! the single unified Lucia's executable.

pub mod bundle;
pub mod config;
pub mod doctor;
pub mod hardware;
pub mod remote;
pub mod runner;

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowExtWindows;
use tao::window::WindowBuilder;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
use wry::WebViewBuilder;
use wry::http::{Response, header::CONTENT_TYPE};

use self::bundle::{RuntimePaths, ensure_runtime};
use self::config::{
    CustomBuild, LauncherConfig, WorkspacePaths, apply_preset, get_ini_key, load_config, save_config, set_ini_key,
};
use self::doctor::{
    DoctorCheck, Telemetry, backup_saves, clear_shader_cache, fix_nvidia_shader_heap, read_telemetry, run_doctor,
    run_repair, running_game_processes, stop_game_processes,
};
use self::hardware::{HardwareInfo, detect, detect_ram, recommend};
use self::remote::RemotePlayInfo;
use self::runner::{BuildEntry, launch_build, list_builds};

const HTML_INDEX: &[u8] = include_bytes!("assets/index.html");
const IMG_HERO: &[u8] = include_bytes!("assets/hero.jpg");
const IMG_ZEN3: &[u8] = include_bytes!("assets/card-zen3.jpg");
const IMG_CINEMA: &[u8] = include_bytes!("assets/card-cinema.jpg");
const IMG_TURBO: &[u8] = include_bytes!("assets/card-turbo.jpg");

/// Detaches the auto-created console window when double-clicked from Windows Explorer,
/// while keeping stdout/stderr intact if invoked from an existing terminal.
pub fn detach_console_if_explorer() {
    let mut pids = [0u32; 4];
    // SAFETY: valid buffer and length for `GetConsoleProcessList`.
    let count = unsafe { GetConsoleProcessList(pids.as_mut_slice()) };
    if count <= 1 {
        // SAFETY: safe to detach our own Explorer-spawned console.
        let _ = unsafe { FreeConsole() };
    }
}

#[derive(Debug, Clone)]
enum UserEvent {
    Ipc(String),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcRequest {
    GetStatus,
    ApplyPreset { preset: String },
    AutoOptimize,
    SetSetting { key: String, value: String },
    SelectBuild { build_id: String },
    Launch { build_id: String },
    StopGame,
    RunDoctor,
    RunRepair,
    FixNvidiaHeap,
    ClearShaderCache,
    BackupSaves,
    SelectGameDir,
    AddBuild,
    RemoveBuild { build_id: String },
    OpenPath { kind: String },
}

#[derive(Debug, Serialize)]
struct SettingsSnapshot {
    console: String,
    upscaler: String,
    upscaler_mode: String,
    frame_generation: String,
    frame_generator: String,
    dlss_preset: String,
    prompts: String,
    stream_budget: String,
    vram_guard: bool,
    trainer: bool,
    skip_intro: bool,
    skip_prewarm: bool,
    remote_play: bool,
    remote_width: u32,
    remote_fps: u32,
}

#[derive(Debug, Serialize)]
struct StatusPayload {
    hardware: HardwareInfo,
    recommended_summary: String,
    game_dir: Option<String>,
    game_dir_ok: bool,
    running: Vec<String>,
    selected_build: String,
    builds: Vec<BuildEntry>,
    telemetry: Telemetry,
    settings: SettingsSnapshot,
    remote: RemotePlayInfo,
    toast: Option<String>,
    doctor: Option<Vec<DoctorCheck>>,
}

struct AppState {
    paths: WorkspacePaths,
    cfg: LauncherConfig,
    hw: HardwareInfo,
    rt: RuntimePaths,
}

impl AppState {
    fn snapshot(&mut self, toast: Option<String>, doctor: Option<Vec<DoctorCheck>>) -> StatusPayload {
        let (total_ram, free_ram) = detect_ram();
        self.hw.ram_total_mb = total_ram;
        self.hw.ram_free_mb = free_ram;

        let game_dir = self.paths.resolve_game_dir(&self.cfg);
        let running: Vec<String> = running_game_processes().into_iter().map(|(_, n)| n).collect();
        let builds = list_builds(&self.paths, &self.cfg);
        if !builds.iter().any(|b| b.id == self.cfg.selected_build)
            && let Some(first) = builds.first()
        {
            self.cfg.selected_build = first.id.clone();
        }
        let rec = recommend(&self.hw);
        let settings = SettingsSnapshot {
            console: self.cfg.console.clone(),
            upscaler: get_ini_key(&self.paths.settings_ini, "upscaler", rec.upscaler),
            upscaler_mode: get_ini_key(&self.paths.settings_ini, "upscaler_mode", rec.upscaler_mode),
            frame_generation: get_ini_key(&self.paths.settings_ini, "frame_generation", "2x"),
            frame_generator: get_ini_key(&self.paths.settings_ini, "frame_generator", rec.frame_generator),
            dlss_preset: self.cfg.dlss_preset.clone(),
            prompts: self.cfg.prompts.clone(),
            stream_budget: get_ini_key(&self.paths.options_ini, "stream_budget", "4000"),
            vram_guard: self.cfg.vram_guard,
            trainer: self.cfg.trainer,
            skip_intro: self.cfg.skip_intro,
            skip_prewarm: self.cfg.skip_prewarm,
            remote_play: self.cfg.remote_play,
            remote_width: self.cfg.remote_width,
            remote_fps: self.cfg.remote_fps,
        };

        StatusPayload {
            hardware: self.hw.clone(),
            recommended_summary: rec.summary,
            game_dir_ok: game_dir.is_some(),
            game_dir: game_dir.map(|p| p.to_string_lossy().into_owned()),
            running,
            selected_build: self.cfg.selected_build.clone(),
            builds,
            telemetry: read_telemetry(&self.paths),
            settings,
            remote: remote::snapshot(self.cfg.remote_play),
            toast,
            doctor,
        }
    }
}

pub fn run() -> Result<()> {
    let paths = WorkspacePaths::discover();
    let rt = ensure_runtime(&paths.exe_dir);
    let hw = detect();
    let cfg = load_config(&paths.config_json);
    let state = Arc::new(Mutex::new(AppState { paths, cfg, hw, rt }));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Lucia's VI — Unified Launcher & Runtime")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(980.0, 680.0))
        .build(&event_loop)?;

    // Enable native Windows 11 dark titlebar.
    let dark: i32 = 1;
    // SAFETY: valid HWND and pointer to BOOL (i32) for DWMWA_USE_IMMERSIVE_DARK_MODE.
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(window.hwnd() as *mut core::ffi::c_void),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<i32>() as u32,
        )
    };

    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_custom_protocol("app".to_owned(), move |_id, request| {
            let path = request.uri().path();
            let (mime, bytes): (&str, &'static [u8]) = match path {
                "/" | "/index.html" => ("text/html; charset=utf-8", HTML_INDEX),
                "/assets/hero.jpg" => ("image/jpeg", IMG_HERO),
                "/assets/card-zen3.jpg" => ("image/jpeg", IMG_ZEN3),
                "/assets/card-cinema.jpg" => ("image/jpeg", IMG_CINEMA),
                "/assets/card-turbo.jpg" => ("image/jpeg", IMG_TURBO),
                _ => ("text/plain; charset=utf-8", b"Not Found"),
            };
            Response::builder()
                .header(CONTENT_TYPE, mime)
                .body(Cow::Borrowed(bytes))
                .unwrap()
        })
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::Ipc(req.into_body()));
        })
        .with_url("app://localhost/")
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                remote::stop_session();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Ipc(raw)) => {
                let Ok(req) = serde_json::from_str::<IpcRequest>(&raw) else {
                    return;
                };
                let payload = handle_ipc(req, &state);
                if let Ok(json) = serde_json::to_string(&payload) {
                    let js = format!("window.__onLauncherState && window.__onLauncherState({json});");
                    let _ = webview.evaluate_script(&js);
                }
            }
            _ => {}
        }
    });
}

fn handle_ipc(req: IpcRequest, state: &Arc<Mutex<AppState>>) -> StatusPayload {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    match req {
        IpcRequest::GetStatus => s.snapshot(None, None),
        IpcRequest::SelectBuild { build_id } => {
            s.cfg.selected_build = build_id.clone();
            if build_id == "builtin-series-x" {
                s.cfg.console = "series-x".to_owned();
            } else if build_id == "builtin-series-s" {
                s.cfg.console = "series-s".to_owned();
            }
            save_config(&s.paths.config_json, &s.cfg);
            s.snapshot(None, None)
        }
        IpcRequest::ApplyPreset { preset } => {
            let paths = s.paths.clone();
            let hw = s.hw.clone();
            apply_preset(&paths, &mut s.cfg, &hw, &preset);
            s.snapshot(Some(format!("Applied preset: {preset}")), None)
        }
        IpcRequest::AutoOptimize => {
            let rec = recommend(&s.hw);
            let paths = s.paths.clone();
            let hw = s.hw.clone();
            apply_preset(&paths, &mut s.cfg, &hw, rec.preset_id);
            s.snapshot(Some(format!("Auto-optimized: {}", rec.summary)), None)
        }
        IpcRequest::SetSetting { key, value } => {
            match key.as_str() {
                "console" => {
                    s.cfg.console = value.clone();
                    s.cfg.selected_build = if value == "series-x" {
                        "builtin-series-x".to_owned()
                    } else {
                        "builtin-series-s".to_owned()
                    };
                }
                "upscaler" => set_ini_key(&s.paths.settings_ini, "upscaler", &value),
                "upscaler_mode" => set_ini_key(&s.paths.settings_ini, "upscaler_mode", &value),
                "frame_generation" => set_ini_key(&s.paths.settings_ini, "frame_generation", &value),
                "dlss_preset" => s.cfg.dlss_preset = value,
                "prompts" => s.cfg.prompts = value,
                "stream_budget" => set_ini_key(&s.paths.options_ini, "stream_budget", &value),
                "vram_guard" => s.cfg.vram_guard = value == "1" || value == "true",
                "trainer" => s.cfg.trainer = value == "1" || value == "true",
                "skip_intro" => s.cfg.skip_intro = value == "1" || value == "true",
                "skip_prewarm" => s.cfg.skip_prewarm = value == "1" || value == "true",
                "remote_play" => {
                    let on = value == "1" || value == "true";
                    s.cfg.remote_play = on;
                    if !on {
                        remote::stop_session();
                    }
                }
                "remote_width" => {
                    if let Ok(w) = value.parse::<u32>() {
                        s.cfg.remote_width = w.clamp(960, 1920);
                    }
                }
                "remote_fps" => {
                    if let Ok(f) = value.parse::<u32>() {
                        s.cfg.remote_fps = f.clamp(30, 60);
                    }
                }
                _ => {}
            }
            save_config(&s.paths.config_json, &s.cfg);
            s.snapshot(Some("Setting saved".to_owned()), None)
        }
        IpcRequest::Launch { build_id } => {
            if !running_game_processes().is_empty() {
                return s.snapshot(Some("Game is already running! Stop it first.".to_owned()), None);
            }
            let pin = if s.cfg.remote_play {
                let pin = remote::generate_pin();
                remote::start_session(8787, pin.clone());
                Some(pin)
            } else {
                remote::stop_session();
                None
            };
            match launch_build(&build_id, &s.paths, &s.cfg, &s.hw, &s.rt, pin.as_deref()) {
                Ok(msg) => s.snapshot(Some(msg), None),
                Err(err) => {
                    remote::stop_session();
                    s.snapshot(Some(err), None)
                }
            }
        }
        IpcRequest::StopGame => {
            remote::stop_session();
            let n = stop_game_processes();
            s.snapshot(Some(format!("Stopped {n} running game process(es).")), None)
        }
        IpcRequest::RunDoctor => {
            let checks = run_doctor(&s.paths, &s.cfg, &s.hw, &s.rt);
            s.snapshot(None, Some(checks))
        }
        IpcRequest::RunRepair => {
            let msg = run_repair(&s.paths);
            let checks = run_doctor(&s.paths, &s.cfg, &s.hw, &s.rt);
            s.snapshot(Some(msg), Some(checks))
        }
        IpcRequest::FixNvidiaHeap => {
            let msg = match fix_nvidia_shader_heap(&s.paths) {
                Ok(ok) => ok,
                Err(err) => err,
            };
            let checks = run_doctor(&s.paths, &s.cfg, &s.hw, &s.rt);
            s.snapshot(Some(msg), Some(checks))
        }
        IpcRequest::ClearShaderCache => {
            let msg = match clear_shader_cache(&s.paths) {
                Ok(ok) => ok,
                Err(err) => err,
            };
            let checks = run_doctor(&s.paths, &s.cfg, &s.hw, &s.rt);
            s.snapshot(Some(msg), Some(checks))
        }
        IpcRequest::BackupSaves => {
            let msg = match backup_saves(&s.paths) {
                Ok(ok) => ok,
                Err(err) => err,
            };
            s.snapshot(Some(msg), None)
        }
        IpcRequest::SelectGameDir => {
            if let Some(folder) = rfd::FileDialog::new()
                .set_title("Select folder containing game_scarlett_master.exe")
                .pick_folder()
            {
                if folder.join("game_scarlett_master.exe").is_file() {
                    let paths = s.paths.clone();
                    paths.save_game_dir(&folder, &mut s.cfg);
                    return s.snapshot(Some(format!("Game folder saved: {}", folder.display())), None);
                }
                return s.snapshot(
                    Some("game_scarlett_master.exe was not found in the selected folder.".to_owned()),
                    None,
                );
            }
            s.snapshot(None, None)
        }
        IpcRequest::AddBuild => {
            if let Some(file) = rfd::FileDialog::new()
                .set_title("Select another build (.exe or .cmd)")
                .add_filter("Executables & Scripts", &["exe", "cmd", "bat"])
                .pick_file()
            {
                let name = file
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Custom Build".to_owned());
                let ext = file
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_else(|| "exe".to_owned());
                let kind = if ext == "cmd" || ext == "bat" { "cmd" } else { "exe" };
                let id = format!(
                    "custom-{:08x}",
                    blake3::hash(file.to_string_lossy().as_bytes()).as_bytes()[0..4]
                        .iter()
                        .fold(0u32, |a, &b| (a << 8) | b as u32)
                );
                if !s.cfg.custom_builds.iter().any(|b| b.id == id) {
                    s.cfg.custom_builds.push(CustomBuild {
                        id: id.clone(),
                        name: name.clone(),
                        path: file.to_string_lossy().into_owned(),
                        kind: kind.to_owned(),
                    });
                }
                s.cfg.selected_build = id;
                save_config(&s.paths.config_json, &s.cfg);
                return s.snapshot(Some(format!("Added build: {name}")), None);
            }
            s.snapshot(None, None)
        }
        IpcRequest::RemoveBuild { build_id } => {
            s.cfg.custom_builds.retain(|b| b.id != build_id);
            if s.cfg.selected_build == build_id {
                s.cfg.selected_build = "builtin-series-s".to_owned();
            }
            save_config(&s.paths.config_json, &s.cfg);
            s.snapshot(Some("Removed custom build".to_owned()), None)
        }
        IpcRequest::OpenPath { kind } => {
            let target = match kind.as_str() {
                "logs" => {
                    let log = s.paths.logs_dir.join("play.log");
                    if log.is_file() { log } else { s.paths.logs_dir.clone() }
                }
                "screenshots" => {
                    let dir = std::env::var_os("LOCALAPPDATA")
                        .map(|b| std::path::PathBuf::from(b).join("Lucias").join("screenshots"))
                        .unwrap_or_else(|| s.paths.root_dir.join("screenshots"));
                    let _ = std::fs::create_dir_all(&dir);
                    dir
                }
                _ => s.paths.root_dir.clone(),
            };
            let _ = std::process::Command::new("explorer.exe").arg(target).spawn();
            s.snapshot(None, None)
        }
    }
}
