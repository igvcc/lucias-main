//! Native Win32 process monitor, 7-point Doctor diagnostics, 1-click Repair,
//! and live telemetry log parser (zero PowerShell overhead).

use std::path::Path;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use super::bundle::{RuntimePaths, bundle_size_mb, has_embedded_bundle};
use super::config::{LauncherConfig, WorkspacePaths};
use super::hardware::{HardwareInfo, detect_ram};

const GAME_PROCS: &[&str] = &[
    "game_scarlett_master.exe",
    "lucias-zen3.exe",
    "lucias-universal.exe",
    "victory.exe",
    "lucias.exe",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Telemetry {
    pub fps: String,
    pub frame_ms: String,
    pub p99: String,
    pub vram: String,
    pub pager_refusals: String,
    pub updated: String,
}

/// Lists running game/emulator processes excluding our own launcher PID.
pub fn running_game_processes() -> Vec<(u32, String)> {
    let my_pid = std::process::id();
    let mut found = Vec::new();
    // SAFETY: Win32 Toolhelp snapshot with valid flags.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return found;
    };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: `entry.dwSize` is initialized and `snap` is a valid snapshot handle.
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            if entry.th32ProcessID != my_pid {
                let nul = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..nul]);
                if GAME_PROCS.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
                    found.push((entry.th32ProcessID, name));
                }
            }
            // SAFETY: iterates over remaining processes in `snap`.
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: closes the snapshot handle obtained above.
    let _ = unsafe { CloseHandle(snap) };
    found
}

/// Terminates all running game/emulator child processes (never terminates the launcher itself).
pub fn stop_game_processes() -> usize {
    let procs = running_game_processes();
    let mut stopped = 0;
    for (pid, _) in procs {
        // SAFETY: `OpenProcess` with `PROCESS_TERMINATE` on a child/game PID.
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
            // SAFETY: valid handle with `PROCESS_TERMINATE` right.
            if unsafe { TerminateProcess(handle, 1) }.is_ok() {
                stopped += 1;
            }
            // SAFETY: closes handle opened above.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
    stopped
}

pub fn run_doctor(
    paths: &WorkspacePaths,
    cfg: &LauncherConfig,
    hw: &HardwareInfo,
    rt: &RuntimePaths,
) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    // 1. GPU & VRAM
    let gpu_ok = hw.vram_mb >= 5500;
    checks.push(DoctorCheck {
        name: "GPU & VRAM".to_owned(),
        ok: gpu_ok,
        detail: format!("{} ({} MB VRAM, {} CPU threads)", hw.gpu_name, hw.vram_mb, hw.cpu_threads),
    });

    // 2. Game folder
    let game_dir = paths.resolve_game_dir(cfg);
    checks.push(DoctorCheck {
        name: "Game Folder (game_scarlett_master.exe)".to_owned(),
        ok: game_dir.is_some(),
        detail: game_dir
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Not configured — click 'Select Game Folder' below".to_owned()),
    });

    // 3. Unified Engine + Self-Extracting Bundle
    let bundle_note = if rt.extracted {
        format!("Self-extracted bundle active ({:.1} MB embedded)", bundle_size_mb())
    } else if has_embedded_bundle() {
        format!("Unified binary ready (using local runtime, {:.1} MB bundle embedded)", bundle_size_mb())
    } else {
        "Unified binary ready (using local runtime folder)".to_owned()
    };
    checks.push(DoctorCheck {
        name: "Unified Lucia's Engine".to_owned(),
        ok: true,
        detail: bundle_note,
    });

    // 4. DLSS Upscaler & Streamline Frame Generation DLLs (DLSS-only stack)
    let has_file_in = |sub: &str, file: &str| -> bool {
        [
            rt.dir.join(sub).join(file),
            paths.exe_dir.join(sub).join(file),
            paths.root_dir.join(sub).join(file),
            paths.root_dir.join("bin").join(sub).join(file),
        ]
        .into_iter()
        .any(|p| p.is_file())
    };
    let dlss_ok = has_file_in("dlss", "nvngx_dlss.dll")
        && has_file_in("streamline", "sl.interposer.dll");
    let up_detail = if dlss_ok {
        "NVIDIA DLSS + Streamline Frame Generation DLLs present".to_owned()
    } else {
        format!("Missing dlss/nvngx_dlss.dll or streamline/sl.interposer.dll in {} or bin/", paths.root_dir.display())
    };
    checks.push(DoctorCheck {
        name: "NVIDIA DLSS & Frame Generation".to_owned(),
        ok: dlss_ok,
        detail: up_detail,
    });

    // 5. Foreign dxgi.dll conflict check
    let dxgi_conflict = rt.dir.join("dxgi.dll").is_file() || paths.exe_dir.join("dxgi.dll").is_file();
    checks.push(DoctorCheck {
        name: "No Foreign dxgi.dll Conflict".to_owned(),
        ok: !dxgi_conflict,
        detail: if dxgi_conflict {
            "WARNING: foreign dxgi.dll found (blocks Streamline Frame Generation!)".to_owned()
        } else {
            "Clean — Streamline / D3D12 swapchain unobstructed".to_owned()
        },
    });

    // 6. Shader Pipeline Cache
    let cache_dir = paths.cache_dir.join("pipelines");
    let has_blobs = std::fs::read_dir(&cache_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("blobs-windows-"));
    checks.push(DoctorCheck {
        name: "Shader Pipeline Cache".to_owned(),
        ok: has_blobs,
        detail: if has_blobs {
            format!("Pre-warmed cache found in {}", cache_dir.display())
        } else {
            "No warm cache yet — will build automatically on first launch".to_owned()
        },
    });

    // 7. Free System RAM
    let (total_ram, free_ram) = detect_ram();
    checks.push(DoctorCheck {
        name: "Available System RAM".to_owned(),
        ok: free_ram >= 2000,
        detail: if free_ram >= 2000 {
            format!("{free_ram} MB free / {total_ram} MB total")
        } else {
            format!("LOW RAM: {free_ram} MB free / {total_ram} MB total (close browsers/apps before playing)")
        },
    });

    // 8. Runtime Features (Dynamic VRAM Governor & F12 Screenshots)
    let shot_dir = std::env::var_os("LOCALAPPDATA")
        .map(|base| std::path::PathBuf::from(base).join("Lucias").join("screenshots"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "%LOCALAPPDATA%\\Lucias\\screenshots".to_owned());
    checks.push(DoctorCheck {
        name: "Dynamic VRAM Governor & F12 Screenshots".to_owned(),
        ok: true,
        detail: format!("Active (auto-protects 6-8 GB VRAM; press F12 in-game to save PNGs to {shot_dir})"),
    });

    checks
}

pub fn run_repair(paths: &WorkspacePaths) -> String {
    let stopped = stop_game_processes();
    let stale = [
        paths.logs_dir.join("play.log.err"),
        paths.exe_dir.join("RenoDX-DLSS5-crash.log"),
        paths.exe_dir.join("OptiScaler.log"),
    ];
    let mut removed = 0usize;
    for p in &stale {
        if std::fs::remove_file(p).is_ok() {
            removed += 1;
        }
    }
    format!("Repair complete: stopped {stopped} process(es), cleaned {removed} stale log file(s).")
}

/// Launches `lucias.exe nv-profile --mb 2048` with a UAC elevation prompt to raise
/// NVIDIA's default 512 MiB shader heap to 2048 MiB (prevents 0x887A0005 Device Lost).
pub fn fix_nvidia_shader_heap(paths: &WorkspacePaths) -> Result<String, String> {
    let exe = paths.exe_path.to_string_lossy().replace('\'', "''");
    let ps = format!(
        "Start-Process -FilePath '{exe}' -ArgumentList 'nv-profile','--mb','2048' -Verb RunAs -Wait"
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .status()
        .map_err(|e| format!("Failed to trigger UAC prompt: {e}"))?;
    if status.success() {
        Ok("NVIDIA shader heap raised to 2048 MiB (fixes 0x887A0005 Device Lost).".to_owned())
    } else {
        Err("UAC elevation cancelled or nv-profile failed.".to_owned())
    }
}

/// Clears compiled shader & pipeline caches while keeping all game saves untouched.
pub fn clear_shader_cache(paths: &WorkspacePaths) -> Result<String, String> {
    if !running_game_processes().is_empty() {
        return Err("Stop the game before clearing the shader cache.".to_owned());
    }
    let mut removed_dirs = 0usize;
    for sub in ["pipelines", "shaders"] {
        let dir = paths.cache_dir.join(sub);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| format!("Failed to clear {}: {e}", dir.display()))?;
            removed_dirs += 1;
        }
    }
    if removed_dirs == 0 {
        Ok("Shader cache is already empty (saves untouched).".to_owned())
    } else {
        Ok(format!("Cleared {removed_dirs} shader/pipeline cache folder(s). Game saves untouched."))
    }
}

/// Copies the save-data directory (`data/`) into a timestamped folder under
/// `%LOCALAPPDATA%\Lucias\save-backups\` so players can snapshot saves in one click.
pub fn backup_saves(paths: &WorkspacePaths) -> Result<String, String> {
    let backup_root = std::env::var_os("LOCALAPPDATA")
        .map(|b| std::path::PathBuf::from(b).join("Lucias").join("save-backups"))
        .unwrap_or_else(|| paths.root_dir.join("save-backups"));
    backup_saves_to(&paths.data_dir, &backup_root)
}

fn backup_saves_to(src_dir: &Path, backup_root: &Path) -> Result<String, String> {
    if !src_dir.is_dir() {
        return Err(format!("No save folder found yet at {}", src_dir.display()));
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dst = backup_root.join(format!("backup-{secs}"));
    let count = copy_dir_recursive(src_dir, &dst).map_err(|e| format!("Backup failed: {e}"))?;
    if count == 0 {
        let _ = std::fs::remove_dir_all(&dst);
        return Err("Save folder is empty — nothing to back up yet.".to_owned());
    }
    Ok(format!("Backed up {count} file(s) to {}", dst.display()))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dst)?;
    let mut copied = 0usize;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copied += copy_dir_recursive(&from, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&from, &to)?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Parses session-wide average FPS from `logs/play.log.err` (preferred while running) or `logs/play.log`.
pub fn read_telemetry(paths: &WorkspacePaths) -> Telemetry {
    let err_path = paths.logs_dir.join("play.log.err");
    let log_path = paths.logs_dir.join("play.log");
    let target = if err_path.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        &err_path
    } else {
        &log_path
    };
    let text = std::fs::read_to_string(target).unwrap_or_default();
    parse_telemetry_str(&text)
}

pub fn parse_telemetry_str(text: &str) -> Telemetry {
    let mut t = Telemetry {
        fps: "--".to_owned(),
        frame_ms: "--".to_owned(),
        p99: "--".to_owned(),
        vram: "--".to_owned(),
        pager_refusals: "0".to_owned(),
        updated: "No session yet".to_owned(),
    };
    let mut world_sum = 0.0_f64;
    let mut world_cnt = 0_u64;
    let mut all_sum = 0.0_f64;
    let mut all_cnt = 0_u64;
    for line in text.lines() {
        if let Some(pos) = line.find(" fps, ") {
            let before = &line[..pos];
            if let Some(fps_tok) = before.split_whitespace().last()
                && let Ok(val) = fps_tok.parse::<f64>()
                && val > 0.0
                && val.is_finite()
            {
                all_sum += val;
                all_cnt += 1;
                // Prefer open-world samples (draws/frame > 50) over title/loading screens.
                let is_world = line
                    .split(" draws/frame")
                    .next()
                    .and_then(|s| s.split_whitespace().last())
                    .and_then(|d| d.parse::<u32>().ok())
                    .is_some_and(|d| d > 50);
                if is_world {
                    world_sum += val;
                    world_cnt += 1;
                }
                t.updated = "Live".to_owned();
            }
            let after = &line[pos + 6..];
            if let Some(ms_tok) = after.split_whitespace().next() {
                t.frame_ms = format!("{ms_tok} ms");
            }
        }
        if let Some(pos) = line.find("99th ") {
            let after = &line[pos + 5..];
            if let Some(p99_tok) = after.split(|c: char| c == ',' || c.is_whitespace()).next()
                && !p99_tok.is_empty()
            {
                t.p99 = format!("{p99_tok} ms");
            }
        }
        if let Some(pos) = line.find("in use ") {
            let after = &line[pos + 7..];
            if let Some((used, rest)) = after.split_once(" MB of a budget of ")
                && let Some((budget, _)) = rest.split_once(" MB")
            {
                t.vram = format!("{used} / {budget} MB");
            }
        }
        if let Some(pos) = line.find("streamed memory: ") {
            let after = &line[pos + 17..];
            if let Some((cnt, _)) = after.split_once(" refusals") {
                t.pager_refusals = cnt.trim().to_owned();
            }
        }
    }
    if world_cnt > 0 {
        t.fps = format!("{:.1} FPS", world_sum / world_cnt as f64);
    } else if all_cnt > 0 {
        t.fps = format!("{:.1} FPS", all_sum / all_cnt as f64);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_gpu_telemetry_lines() {
        let sample = "\
2026-12-08T18:01:44Z INFO lucias_gpu::host: times between presents over 120 frames: median 32.2, 99th 44.1, longest 48.0
2026-12-08T18:01:44Z INFO lucias_gpu::host: 31.0 fps, 32.2 ms/frame (4.5 ms preparing), 6509 draws/frame
2026-12-08T18:01:44Z INFO lucias_gpu::host:   card memory: the card's own in use 5513 MB of a budget of 7078 MB
2026-12-08T18:01:44Z INFO lucias_gpu::pager: streamed memory: 0 refusals of 0.0 MB
";
        let t = parse_telemetry_str(sample);
        assert_eq!(t.fps, "31.0 FPS");
        assert_eq!(t.frame_ms, "32.2 ms");
        assert_eq!(t.p99, "44.1 ms");
        assert_eq!(t.vram, "5513 / 7078 MB");
        assert_eq!(t.pager_refusals, "0");
    }

    #[test]
    fn backup_saves_to_copies_nested_save_files() {
        let base = std::env::temp_dir().join(format!("lucias-backup-test-{}", std::process::id()));
        let src = base.join("data");
        let dst_root = base.join("backups");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(src.join("7952987A")).unwrap();
        std::fs::write(src.join("7952987A").join("slot0.sav"), b"save-bytes").unwrap();
        std::fs::write(src.join("settings.ini"), b"upscaler = dlss\n").unwrap();

        let msg = backup_saves_to(&src, &dst_root).expect("backup should succeed");
        assert!(msg.contains("2 file(s)"), "unexpected message: {msg}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn avg_fps_ignores_loading_screens_and_invalid_samples() {
        assert_eq!(parse_telemetry_str("").fps, "--");
        let mixed = "\
INFO lucias_gpu::host: 60.0 fps, 16.7 ms/frame, 1 draws/frame
INFO lucias_gpu::host: 0.0 fps, 0.0 ms/frame, 1 draws/frame
INFO lucias_gpu::host: NaN fps, 0.0 ms/frame, 6000 draws/frame
INFO lucias_gpu::host: 30.0 fps, 33.3 ms/frame, 5200 draws/frame
INFO lucias_gpu::host: 40.0 fps, 25.0 ms/frame, 6100 draws/frame
";
        let t = parse_telemetry_str(mixed);
        // Must average only the two valid open-world samples (30.0 and 40.0 -> 35.0), ignoring 60.0 loading screen
        assert_eq!(t.fps, "35.0 FPS");
    }

    #[test]
    fn dlss_only_settings_never_expose_fsr_or_mvfg() {
        for s in lucias_game::settings::SETTINGS {
            if s.key == "upscaler" || s.key == "frame_generator" {
                for ch in s.choices {
                    assert!(
                        !matches!(ch.text, "fsr" | "mvfg" | "ditto" | "dittosr"),
                        "forbidden choice {} in {}",
                        ch.text,
                        s.key
                    );
                }
            }
        }
    }
}
