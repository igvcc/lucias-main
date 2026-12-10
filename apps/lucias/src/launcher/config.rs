//! Portable configuration, INI editing, preset application, and custom build storage.
//! Zero hardcoded user paths — resolves everything relative to the executable and %APPDATA%.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::hardware::{HardwareInfo, recommend};

const TITLE_ID: &str = "7952987A";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomBuild {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String, // "exe" | "cmd"
}

fn default_rp_width() -> u32 {
    1280
}

fn default_rp_fps() -> u32 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub selected_build: String,
    pub game_dir: Option<String>,
    pub console: String,        // "series-s" | "series-x"
    pub prompts: String,        // "playstation" | "xbox" | "keys" | "auto"
    pub dlss_preset: String,    // "E" | "M"
    pub vram_guard: bool,
    pub trainer: bool,
    pub skip_intro: bool,
    #[serde(default)]
    pub skip_prewarm: bool,
    #[serde(default)]
    pub remote_play: bool,
    #[serde(default = "default_rp_width")]
    pub remote_width: u32,
    #[serde(default = "default_rp_fps")]
    pub remote_fps: u32,
    pub place_pct: u8,
    pub kept_mips_mb: u32,
    pub timer_us: u32,
    pub custom_builds: Vec<CustomBuild>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            selected_build: "builtin-series-s".to_owned(),
            game_dir: None,
            console: "series-s".to_owned(),
            prompts: "playstation".to_owned(),
            dlss_preset: "E".to_owned(),
            vram_guard: true,
            trainer: true,
            skip_intro: true,
            skip_prewarm: false,
            remote_play: false,
            remote_width: 1280,
            remote_fps: 60,
            place_pct: 78,
            kept_mips_mb: 64,
            timer_us: 500,
            custom_builds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkspacePaths {
    pub exe_path: PathBuf,
    pub exe_dir: PathBuf,
    pub root_dir: PathBuf,
    pub settings_ini: PathBuf,
    pub options_ini: PathBuf,
    pub game_dir_file: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub config_json: PathBuf,
}

impl WorkspacePaths {
    pub fn discover() -> Self {
        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lucias.exe"));
        let exe_dir = exe_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();

        // If inside a `bin\` folder, treat parent as root; otherwise use exe's own directory.
        let root_dir = if exe_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
        {
            exe_dir.parent().unwrap_or(&exe_dir).to_path_buf()
        } else {
            exe_dir.clone()
        };

        let config_dir = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| root_dir.clone())
            .join("LuciasLauncher");

        let data_dir = root_dir.join("data");
        let settings_ini = data_dir.join(TITLE_ID).join("settings.ini");
        let options_ini = root_dir.join("options.ini");
        let game_dir_file = root_dir.join("game-dir.txt");
        let logs_dir = root_dir.join("logs");
        let cache_dir = root_dir.join("cache");
        let config_json = config_dir.join("config.json");

        Self {
            exe_path,
            exe_dir,
            root_dir,
            settings_ini,
            options_ini,
            game_dir_file,
            logs_dir,
            cache_dir,
            data_dir,
            config_json,
        }
    }

    pub fn resolve_game_dir(&self, cfg: &LauncherConfig) -> Option<PathBuf> {
        if let Some(ref g) = cfg.game_dir {
            let p = PathBuf::from(g);
            if p.join("game_scarlett_master.exe").is_file() {
                return Some(p);
            }
        }
        if let Ok(raw) = std::fs::read_to_string(&self.game_dir_file) {
            let line = raw.lines().next().unwrap_or("").trim();
            if !line.is_empty() {
                let p = PathBuf::from(line);
                if p.join("game_scarlett_master.exe").is_file() {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn save_game_dir(&self, dir: &Path, cfg: &mut LauncherConfig) {
        let s = dir.to_string_lossy().into_owned();
        cfg.game_dir = Some(s.clone());
        let _ = std::fs::write(&self.game_dir_file, format!("{s}\r\n"));
        save_config(&self.config_json, cfg);
    }
}

pub fn load_config(path: &Path) -> LauncherConfig {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(path: &Path, cfg: &LauncherConfig) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, json);
    }
}

/// Reads an INI `key = value` line, returning `default` if file or key is absent.
pub fn get_ini_key(path: &Path, key: &str, default: &str) -> String {
    let Ok(content) = std::fs::read_to_string(path) else {
        return default.to_owned();
    };
    get_ini_key_str(&content, key).unwrap_or_else(|| default.to_owned())
}

pub fn get_ini_key_str(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// Updates `key = val` in-place while preserving comments and line order.
/// Creates the file or appends the key if missing.
pub fn set_ini_key(path: &Path, key: &str, val: &str) {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let updated = set_ini_key_str(&existing, key, val);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, updated);
}

pub fn set_ini_key_str(content: &str, key: &str, val: &str) -> String {
    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
            && let Some((k, _)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            out.push(format!("{key} = {val}"));
            found = true;
            continue;
        }
        out.push(line.to_owned());
    }
    if !found {
        out.push(format!("{key} = {val}"));
    }
    let mut joined = out.join(line_ending);
    if content.ends_with('\n') || !found {
        joined.push_str(line_ending);
    }
    joined
}

/// Applies one of the 4 curated 1-click graphics presets.
pub fn apply_preset(paths: &WorkspacePaths, cfg: &mut LauncherConfig, hw: &HardwareInfo, preset: &str) {
    let rec = recommend(hw);
    let upscaler = rec.upscaler;
    let fg = rec.frame_generator;

    // Shared optimal base across all presets
    set_ini_key(&paths.settings_ini, "upscaler", upscaler);
    set_ini_key(&paths.settings_ini, "frame_generator", fg);
    set_ini_key(&paths.settings_ini, "frame_generation", "2x");
    set_ini_key(&paths.settings_ini, "reflex", "boost");
    set_ini_key(&paths.settings_ini, "async_compute_enabled", "on");
    set_ini_key(&paths.settings_ini, "transfer_queues_enabled", "off");
    set_ini_key(&paths.settings_ini, "vrs_enabled", "on");
    set_ini_key(&paths.options_ini, "frame_rate", "60");

    match preset {
        "series-s-smooth" => {
            cfg.console = "series-s".to_owned();
            cfg.selected_build = "builtin-series-s".to_owned();
            cfg.dlss_preset = "E".to_owned();
            cfg.place_pct = if hw.vram_mb <= 9500 { 74 } else { 78 };
            cfg.kept_mips_mb = 64;
            set_ini_key(&paths.settings_ini, "resolution", "1920x1080");
            set_ini_key(&paths.settings_ini, "upscaler_mode", "balanced");
            set_ini_key(&paths.settings_ini, "texture_detail", "2 levels down");
            set_ini_key(&paths.settings_ini, "directional_shadow_quality", "medium");
            set_ini_key(&paths.settings_ini, "global_illumination_quality", "medium");
            set_ini_key(&paths.settings_ini, "lighting_quality", "medium");
            set_ini_key(&paths.settings_ini, "reflection_quality", "low");
            set_ini_key(&paths.settings_ini, "local_shadow_quality", "low");
            set_ini_key(&paths.settings_ini, "mirror_quality", "medium");
            set_ini_key(&paths.settings_ini, "particle_quality", "medium");
            set_ini_key(&paths.settings_ini, "subsurface_scatter_quality", "medium");
            set_ini_key(&paths.settings_ini, "pom_quality", "medium");
            set_ini_key(&paths.settings_ini, "tree_quality", "low");
            set_ini_key(&paths.settings_ini, "timecycle_quality", "low");
            set_ini_key(&paths.options_ini, "stream_budget", "4000");
        }
        "series-x-balanced" => {
            cfg.console = "series-x".to_owned();
            cfg.selected_build = "builtin-series-x".to_owned();
            cfg.dlss_preset = "E".to_owned();
            cfg.place_pct = if hw.vram_mb <= 9500 { 80 } else { 84 };
            cfg.kept_mips_mb = 96;
            set_ini_key(&paths.settings_ini, "resolution", "1920x1080");
            set_ini_key(&paths.settings_ini, "upscaler_mode", "balanced");
            set_ini_key(&paths.settings_ini, "texture_detail", "1 level down");
            set_ini_key(&paths.settings_ini, "directional_shadow_quality", "high");
            set_ini_key(&paths.settings_ini, "global_illumination_quality", "medium");
            set_ini_key(&paths.settings_ini, "lighting_quality", "high");
            set_ini_key(&paths.settings_ini, "reflection_quality", "medium");
            set_ini_key(&paths.settings_ini, "mirror_quality", "high");
            set_ini_key(&paths.settings_ini, "particle_quality", "high");
            set_ini_key(&paths.settings_ini, "subsurface_scatter_quality", "high");
            set_ini_key(&paths.settings_ini, "pom_quality", "high");
            set_ini_key(&paths.settings_ini, "tree_quality", "high");
            set_ini_key(&paths.settings_ini, "timecycle_quality", "high");
            set_ini_key(&paths.options_ini, "stream_budget", if hw.vram_mb <= 9500 { "4000" } else { "4200" });
        }
        "series-x-native" => {
            cfg.console = "series-x".to_owned();
            cfg.selected_build = "builtin-series-x".to_owned();
            cfg.dlss_preset = "E".to_owned();
            cfg.place_pct = if hw.vram_mb <= 9500 { 80 } else { 85 };
            cfg.kept_mips_mb = 128;
            set_ini_key(&paths.settings_ini, "resolution", "1920x1080");
            set_ini_key(&paths.settings_ini, "upscaler_mode", "native");
            set_ini_key(
                &paths.settings_ini,
                "texture_detail",
                if hw.vram_mb >= 14000 { "full" } else { "1 level down" },
            );
            set_ini_key(&paths.settings_ini, "directional_shadow_quality", "high");
            set_ini_key(&paths.settings_ini, "global_illumination_quality", "medium");
            set_ini_key(&paths.settings_ini, "lighting_quality", "high");
            set_ini_key(&paths.settings_ini, "reflection_quality", "medium");
            set_ini_key(&paths.options_ini, "stream_budget", if hw.vram_mb >= 14000 { "default" } else { "4000" });
        }
        "turbo-6gb" => {
            cfg.console = "series-s".to_owned();
            cfg.selected_build = "builtin-series-s".to_owned();
            cfg.dlss_preset = "E".to_owned();
            cfg.place_pct = 74;
            cfg.kept_mips_mb = 48;
            set_ini_key(&paths.settings_ini, "resolution", "1280x720");
            set_ini_key(&paths.settings_ini, "upscaler_mode", "balanced");
            set_ini_key(&paths.settings_ini, "texture_detail", "2 levels down");
            set_ini_key(&paths.settings_ini, "directional_shadow_quality", "low");
            set_ini_key(&paths.settings_ini, "global_illumination_quality", "low");
            set_ini_key(&paths.settings_ini, "reflection_quality", "low");
            set_ini_key(&paths.settings_ini, "local_shadow_quality", "low");
            set_ini_key(&paths.options_ini, "stream_budget", "2400");
        }
        _ => {}
    }
    save_config(&paths.config_json, cfg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_edit_preserves_comments_and_updates_in_place() {
        let src = "; comment line\r\nresolution = default\r\nupscaler_mode = quality\r\n";
        let out = set_ini_key_str(src, "upscaler_mode", "balanced");
        assert!(out.contains("; comment line"));
        assert_eq!(get_ini_key_str(&out, "resolution").as_deref(), Some("default"));
        assert_eq!(get_ini_key_str(&out, "upscaler_mode").as_deref(), Some("balanced"));
    }

    #[test]
    fn ini_edit_appends_missing_key() {
        let src = "frame_rate = 60\n";
        let out = set_ini_key_str(src, "stream_budget", "3600");
        assert_eq!(get_ini_key_str(&out, "frame_rate").as_deref(), Some("60"));
        assert_eq!(get_ini_key_str(&out, "stream_budget").as_deref(), Some("3600"));
    }

    #[test]
    fn legacy_config_json_deserializes_with_safe_defaults() {
        let legacy = r#"{
            "selected_build": "builtin-series-s",
            "game_dir": null,
            "console": "series-s",
            "prompts": "playstation",
            "dlss_preset": "E",
            "vram_guard": true,
            "trainer": true,
            "skip_intro": true,
            "place_pct": 78,
            "kept_mips_mb": 64,
            "timer_us": 500,
            "custom_builds": []
        }"#;
        let cfg: LauncherConfig = serde_json::from_str(legacy).expect("legacy config must deserialize");
        assert!(!cfg.skip_prewarm, "skip_prewarm must default to false so cold cache does not stall frame 1");
        assert!(!cfg.remote_play, "remote_play must default to off");
        assert_eq!(cfg.remote_width, 1280);
        assert_eq!(cfg.remote_fps, 60);
    }

    #[test]
    fn eight_gb_quality_and_ultra_presets_use_4000_stream_budget() {
        let dir = std::env::temp_dir().join(format!("lucias_preset_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = WorkspacePaths {
            exe_path: dir.join("Lucias.exe"),
            exe_dir: dir.clone(),
            root_dir: dir.clone(),
            settings_ini: dir.join("settings.ini"),
            options_ini: dir.join("options.ini"),
            game_dir_file: dir.join("game-dir.txt"),
            logs_dir: dir.join("logs"),
            cache_dir: dir.join("cache"),
            data_dir: dir.join("data"),
            config_json: dir.join("config.json"),
        };
        let hw = HardwareInfo {
            gpu_name: "NVIDIA GeForce RTX 3070".into(),
            vendor: super::super::hardware::GpuVendor::Nvidia,
            vram_mb: 8192,
            cpu_threads: 24,
            ram_total_mb: 16384,
            ram_free_mb: 8192,
        };
        let mut cfg = LauncherConfig::default();
        for preset in ["series-s-smooth", "series-x-balanced", "series-x-native"] {
            apply_preset(&paths, &mut cfg, &hw, preset);
            let budget = get_ini_key(&paths.options_ini, "stream_budget", "");
            assert_eq!(budget, "4000", "8 GB {preset} preset must use 4000 MB stream_budget to avoid pager refusal spikes");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
