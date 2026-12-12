//! Universal build discovery and process launcher.
//! Built-in Series S and Series X modes spawn `std::env::current_exe()` in clean
//! emulator mode (`run ...`) with hardware-aware environment variables, keeping the
//! game process completely isolated from WebView2.

use std::fs::File;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::bundle::RuntimePaths;
use super::config::{LauncherConfig, WorkspacePaths, get_ini_key};
use super::hardware::{GpuVendor, HardwareInfo};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildEntry {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub desc: String,
    pub kind: String, // "builtin-series-s" | "builtin-series-x" | "exe" | "cmd"
    pub path: String,
    pub img: String,
    pub recommended: bool,
    pub removable: bool,
}

pub fn list_builds(paths: &WorkspacePaths, cfg: &LauncherConfig) -> Vec<BuildEntry> {
    let exe_str = paths.exe_path.to_string_lossy().into_owned();
    let mut builds = vec![
        BuildEntry {
            id: "builtin-series-s".to_owned(),
            name: "Lucia's Series S (Smooth)".to_owned(),
            tag: "RECOMMENDED • 8 GB VRAM".to_owned(),
            desc: "Built-in unified engine in Series S mode: 3x faster CPU frame prep, Dynamic VRAM Governor, parallel texture detiling, F12 screenshots, ~75-86 FPS with DLSS FG 3x.".to_owned(),
            kind: "builtin-series-s".to_owned(),
            path: exe_str.clone(),
            img: "app://localhost/assets/card-zen3.jpg".to_owned(),
            recommended: true,
            removable: false,
        },
        BuildEntry {
            id: "builtin-series-x".to_owned(),
            name: "Lucia's Series X (1080p)".to_owned(),
            tag: "SERIES X • HIGH GRAPHICS".to_owned(),
            desc: "Built-in unified engine in Xbox Series X mode at 1080p with sharper TD1 textures, fixed 32-lane shadows & 3D clouds, Dynamic VRAM Governor (~72-86 FPS with DLSS FG 3x on 8 GB cards).".to_owned(),
            kind: "builtin-series-x".to_owned(),
            path: exe_str,
            img: "app://localhost/assets/card-cinema.jpg".to_owned(),
            recommended: true,
            removable: false,
        },
    ];

    // Auto-discover sibling builds next to the package root (portable, zero hardcoded paths).
    if let Some(parent) = paths.root_dir.parent()
        && let Ok(rd) = std::fs::read_dir(parent)
    {
        for entry in rd.flatten() {
            let dir = entry.path();
            if !dir.is_dir() || dir == paths.root_dir {
                continue;
            }
            let folder_name = entry.file_name().to_string_lossy().into_owned();
            let probes = [
                dir.join("target").join("release").join("victory.exe"),
                dir.join("target").join("launcher").join("victory.exe"),
                dir.join("lucias-zen3.exe"),
                dir.join("bin").join("lucias.exe"),
            ];
            for probe in probes {
                if probe.is_file() && probe != paths.exe_path {
                    let id = format!("auto-{}", folder_name.to_lowercase().replace(' ', "-"));
                    if !builds.iter().any(|b| b.id == id) {
                        builds.push(BuildEntry {
                            id,
                            name: folder_name.clone(),
                            tag: "LOCAL BUILD".to_owned(),
                            desc: probe.to_string_lossy().into_owned(),
                            kind: "exe".to_owned(),
                            path: probe.to_string_lossy().into_owned(),
                            img: "app://localhost/assets/card-turbo.jpg".to_owned(),
                            recommended: false,
                            removable: false,
                        });
                    }
                    break;
                }
            }
        }
    }

    // User-added custom builds
    for cb in &cfg.custom_builds {
        if Path::new(&cb.path).is_file() {
            builds.push(BuildEntry {
                id: cb.id.clone(),
                name: cb.name.clone(),
                tag: "CUSTOM BUILD".to_owned(),
                desc: cb.path.clone(),
                kind: cb.kind.clone(),
                path: cb.path.clone(),
                img: "app://localhost/assets/card-zen3.jpg".to_owned(),
                recommended: false,
                removable: true,
            });
        }
    }

    builds
}

pub fn launch_build(
    build_id: &str,
    paths: &WorkspacePaths,
    cfg: &LauncherConfig,
    hw: &HardwareInfo,
    rt: &RuntimePaths,
    remote_pin: Option<&str>,
) -> Result<String, String> {
    let builds = list_builds(paths, cfg);
    let Some(build) = builds.into_iter().find(|b| b.id == build_id) else {
        return Err(format!("Build '{build_id}' not found."));
    };

    let Some(game_dir) = paths.resolve_game_dir(cfg) else {
        return Err("Game folder not set! Click 'Select Game Folder' and pick the folder containing game_scarlett_master.exe.".to_owned());
    };
    let title_exe = game_dir.join("game_scarlett_master.exe");

    match build.kind.as_str() {
        "builtin-series-s" | "builtin-series-x" => {
            let is_series_s = build.kind == "builtin-series-s";
            spawn_self_emulator(&title_exe, is_series_s, paths, cfg, hw, rt, remote_pin)?;
            Ok(format!("Launching {}...", build.name))
        }
        "cmd" => {
            let p = PathBuf::from(&build.path);
            let wd = p.parent().unwrap_or(&paths.root_dir);
            Command::new("cmd.exe")
                .args(["/c", &build.path])
                .current_dir(wd)
                .spawn()
                .map_err(|e| format!("Failed to start {}: {e}", build.name))?;
            Ok(format!("Launching {}...", build.name))
        }
        _ => {
            let p = PathBuf::from(&build.path);
            let wd = p.parent().unwrap_or(&paths.root_dir);
            Command::new(&p)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .args([
                    "run",
                    &title_exe.to_string_lossy(),
                    "--execute",
                    "--console",
                    if cfg.console == "series-x" { "series-x" } else { "series-s" },
                    "--",
                    "-skipToIIS",
                ])
                .current_dir(wd)
                .spawn()
                .map_err(|e| format!("Failed to start {}: {e}", build.name))?;
            Ok(format!("Launching {}...", build.name))
        }
    }
}

fn spawn_self_emulator(
    title_exe: &Path,
    is_series_s: bool,
    paths: &WorkspacePaths,
    cfg: &LauncherConfig,
    hw: &HardwareInfo,
    rt: &RuntimePaths,
    remote_pin: Option<&str>,
) -> Result<(), String> {
    let _ = std::fs::create_dir_all(&paths.cache_dir);
    let _ = std::fs::create_dir_all(&paths.data_dir);
    let _ = std::fs::create_dir_all(&paths.logs_dir);

    let frame_rate = get_ini_key(&paths.options_ini, "frame_rate", "60");
    let stream_budget = get_ini_key(&paths.options_ini, "stream_budget", "4000");
    let preload_threads = (hw.cpu_threads / 2).clamp(2, 12);

    let mut cmd = Command::new(&paths.exe_path);
    cmd.current_dir(&paths.root_dir);
    cmd.creation_flags(CREATE_NO_WINDOW);

    // Clear inherited LUCIAS_* variables for a clean, deterministic launch.
    for (k, _) in std::env::vars() {
        if k.starts_with("LUCIAS_") {
            cmd.env_remove(k);
        }
    }

    let find_subdir = |name: &str| -> Option<PathBuf> {
        [
            rt.dir.join(name),
            paths.exe_dir.join(name),
            paths.root_dir.join(name),
            paths.root_dir.join("bin").join(name),
        ]
        .into_iter()
        .find(|p| p.is_dir())
    };

    cmd.env("LUCIAS_CACHE_DIR", &paths.cache_dir);
    cmd.env("LUCIAS_DATA_DIR", &paths.data_dir);
    cmd.env("LUCIAS_FRAME_RATE", &frame_rate);
    cmd.env("LUCIAS_FRAME_GENERATOR", "dlss");
    if let Some(dlss) = find_subdir("dlss") {
        cmd.env("LUCIAS_DLSS_PATH", dlss);
    }
    if let Some(sr) = find_subdir("shader-replace") {
        cmd.env("LUCIAS_SHADER_REPLACE", sr);
    }
    if let Some(sl) = find_subdir("streamline") {
        cmd.env("LUCIAS_STREAMLINE_DIR", sl);
    }
    if let Some(mfg_dir) = find_subdir("mfg") {
        for dll in ["MFGUnlocker.dll", "winmm.dll"] {
            let p = mfg_dir.join(dll);
            if p.is_file() {
                cmd.env("LUCIAS_MFG_UNLOCKER", "1");
                cmd.env("LUCIAS_MFG_UNLOCKER_DLL", p);
                break;
            }
        }
    }
    if rt.dir.join("SDL3.dll").is_file() {
        cmd.env("LUCIAS_SDL_PATH", &rt.dir);
    } else if paths.root_dir.join("bin").join("SDL3.dll").is_file() {
        cmd.env("LUCIAS_SDL_PATH", paths.root_dir.join("bin"));
    }
    cmd.env("LUCIAS_DS_TRIGGERS", "1");
    cmd.env("LUCIAS_PROMPTS", &cfg.prompts);
    cmd.env("LUCIAS_TRAINER", if cfg.trainer { "1" } else { "0" });
    cmd.env("LUCIAS_GAME_ACTIONS", if cfg.trainer { "1" } else { "0" });
    cmd.env("LUCIAS_PREWARM_NO_HOLD", "1");
    if cfg.skip_prewarm {
        cmd.env("LUCIAS_SKIP_PREWARM", "1");
    } else {
        cmd.env("LUCIAS_HOT_PREWARM", "1");
    }
    cmd.env("LUCIAS_NATIVE_F16", "0");
    cmd.env("LUCIAS_PRELOAD_THREADS", preload_threads.to_string());
    cmd.env("LUCIAS_TEXTURE_AT_CACHE", "1");
    cmd.env("LUCIAS_COPY_MEMO", "1");
    cmd.env("LUCIAS_HEAP_COALESCE_GAP", "4096");
    cmd.env("LUCIAS_DISPLAY_MODE", "borderless");
    let kept_mips_mb = if hw.vram_mb >= 7500 && cfg.vram_guard {
        cfg.kept_mips_mb.max(96)
    } else {
        cfg.kept_mips_mb
    };
    cmd.env("LUCIAS_KEPT_MIPS_MB", kept_mips_mb.to_string());
    cmd.env("LUCIAS_PIPELINE_WAIT_MS", "8");
    cmd.env("LUCIAS_KEEP_WORLD_LOAD", "1");
    cmd.env("LUCIAS_XMA_PRIORITY", "2");
    cmd.env("LUCIAS_VRAM_GUARD", if cfg.vram_guard { "1" } else { "0" });
    let effective_place_pct = if is_series_s { cfg.place_pct.min(66) } else { cfg.place_pct };
    cmd.env("LUCIAS_PLACE_PCT", effective_place_pct.to_string());
    cmd.env("LUCIAS_TIMER_US", cfg.timer_us.to_string());
    cmd.env("LUCIAS_DLSS_PRESET", &cfg.dlss_preset);
    cmd.env("LUCIAS_CARD_TIMES", "1");

    if is_series_s {
        // With vram_guard active on >=7.5 GB GPUs we have ~800 MB headroom; use 1 level down
        // for sharper textures while DynamicGovernor still steps down at >=92% VRAM.
        let detail = if hw.vram_mb >= 7500 && cfg.vram_guard { "1" } else { "2" };
        cmd.env("LUCIAS_TEXTURE_DETAIL", detail);
    } else {
        cmd.env("LUCIAS_RESOLUTION", "1920x1080");
        cmd.env("LUCIAS_TEXTURE_DETAIL", if hw.vram_mb >= 14000 { "0" } else { "1" });
    }

    // Built-in Remote Play (H.264 NVENC + WebSocket) when enabled in launcher.
    if let Some(pin) = remote_pin {
        cmd.env("LUCIAS_REMOTE_PLAY", "1");
        cmd.env("LUCIAS_REMOTE_PORT", "8787");
        cmd.env("LUCIAS_REMOTE_PIN", pin);
        cmd.env("LUCIAS_REMOTE_WIDTH", cfg.remote_width.clamp(960, 1920).to_string());
        cmd.env("LUCIAS_REMOTE_FPS", cfg.remote_fps.clamp(30, 60).to_string());
        cmd.env("LUCIAS_REMOTE_BITRATE", "3500");
    } else {
        // Enable MFG Unlocker only on NVIDIA GPUs when the DLL is available and Remote Play is off.
        let mfg_dll = rt.dir.join("mfg").join("MFGUnlocker.dll");
        if hw.vendor == GpuVendor::Nvidia && mfg_dll.is_file() {
            cmd.env("LUCIAS_MFG_UNLOCKER", "1");
            cmd.env("LUCIAS_MFG_UNLOCKER_DLL", &mfg_dll);
        }
    }

    cmd.arg("run").arg(title_exe).arg("--execute");
    if is_series_s {
        cmd.args(["--console", "series-s"]);
    }
    if !stream_budget.eq_ignore_ascii_case("default") && !stream_budget.is_empty() {
        cmd.args(["--stream-budget", &stream_budget]);
    }
    cmd.arg("--");
    if cfg.skip_intro {
        cmd.arg("-skipToIIS");
    }

    // Redirect stdin to null (critical after `FreeConsole()`, otherwise Windows
    // `CreateProcessW` returns `ERROR_NOT_SUPPORTED` / os error 50) and capture
    // stdout/stderr to logs/play.log and logs/play.log.err for live telemetry.
    cmd.stdin(Stdio::null());
    match File::create(paths.logs_dir.join("play.log")) {
        Ok(out_file) => { cmd.stdout(Stdio::from(out_file)); }
        Err(_) => { cmd.stdout(Stdio::null()); }
    }
    match File::create(paths.logs_dir.join("play.log.err")) {
        Ok(err_file) => { cmd.stderr(Stdio::from(err_file)); }
        Err(_) => { cmd.stderr(Stdio::null()); }
    }

    cmd.spawn().map_err(|e| format!("Failed to launch emulator: {e}"))?;
    Ok(())
}
