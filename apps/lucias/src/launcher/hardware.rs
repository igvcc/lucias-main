//! Native Windows DXGI GPU/VRAM, CPU thread, and system RAM auto-detection.
//! Used to tailor graphics presets and runtime switches to any PC (NVIDIA, AMD, Intel).

use serde::{Deserialize, Serialize};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub gpu_name: String,
    pub vendor: GpuVendor,
    pub vram_mb: u64,
    pub cpu_threads: usize,
    pub ram_total_mb: u64,
    pub ram_free_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecommendedProfile {
    pub preset_id: &'static str,
    pub console: &'static str,
    pub upscaler: &'static str,
    pub upscaler_mode: &'static str,
    pub frame_generator: &'static str,
    pub frame_generation: &'static str,
    pub dlss_preset: &'static str,
    pub texture_detail: u8,
    pub stream_budget: &'static str,
    pub place_pct: u8,
    pub kept_mips_mb: u32,
    pub summary: String,
}

pub fn detect() -> HardwareInfo {
    let (gpu_name, vendor, vram_mb) = detect_gpu();
    let cpu_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
    let (ram_total_mb, ram_free_mb) = detect_ram();
    HardwareInfo { gpu_name, vendor, vram_mb, cpu_threads, ram_total_mb, ram_free_mb }
}

pub fn detect_ram() -> (u64, u64) {
    let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `dwLength` is initialized to the exact struct size as required by Win32.
    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
        (mem.ullTotalPhys / (1024 * 1024), mem.ullAvailPhys / (1024 * 1024))
    } else {
        (16384, 4096)
    }
}

fn detect_gpu() -> (String, GpuVendor, u64) {
    // SAFETY: `CreateDXGIFactory1` has no preconditions and returns a COM interface.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return ("Unknown GPU".to_owned(), GpuVendor::Other, 8192);
    };

    let mut best: Option<(String, GpuVendor, u64)> = None;
    let mut idx = 0u32;
    loop {
        // SAFETY: enumerates adapters until DXGI_ERROR_NOT_FOUND.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(idx) }) else {
            break;
        };
        idx += 1;
        // SAFETY: plain COM getter on valid adapter.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 || desc.VendorId == 0x1414 {
            continue;
        }
        let nul = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..nul]).trim().to_owned();
        let vendor = match desc.VendorId {
            0x10DE => GpuVendor::Nvidia,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x8086 => GpuVendor::Intel,
            _ => GpuVendor::Other,
        };
        let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        let replace = match &best {
            None => true,
            Some((_, _, best_vram)) => vram_mb > *best_vram,
        };
        if replace {
            best = Some((name, vendor, vram_mb));
        }
    }
    best.unwrap_or_else(|| ("Unknown GPU".to_owned(), GpuVendor::Other, 8192))
}

/// Computes safe, stutter-free defaults tailored to the detected GPU vendor and VRAM.
pub fn recommend(hw: &HardwareInfo) -> RecommendedProfile {
    let (upscaler, frame_generator) = ("dlss", "dlss");

    if hw.vram_mb <= 6500 {
        RecommendedProfile {
            preset_id: "turbo-6gb",
            console: "series-s",
            upscaler,
            upscaler_mode: "balanced",
            frame_generator,
            frame_generation: "2x",
            dlss_preset: "E",
            texture_detail: 2,
            stream_budget: "2400",
            place_pct: 74,
            kept_mips_mb: 48,
            summary: format!("{} ({} MB) — Turbo Low-VRAM preset ({})", hw.gpu_name, hw.vram_mb, upscaler.to_uppercase()),
        }
    } else if hw.vram_mb <= 9500 {
        RecommendedProfile {
            preset_id: "series-s-smooth",
            console: "series-s",
            upscaler,
            upscaler_mode: "balanced",
            frame_generator,
            frame_generation: "2x",
            dlss_preset: "E",
            texture_detail: 2,
            stream_budget: "4000",
            place_pct: 78,
            kept_mips_mb: 64,
            summary: format!("{} ({} MB) — Series S Smooth 1080p ({} + FG 2x)", hw.gpu_name, hw.vram_mb, upscaler.to_uppercase()),
        }
    } else if hw.vram_mb <= 13500 {
        RecommendedProfile {
            preset_id: "series-x-balanced",
            console: "series-x",
            upscaler,
            upscaler_mode: "quality",
            frame_generator,
            frame_generation: "2x",
            dlss_preset: "E",
            texture_detail: 1,
            stream_budget: "4200",
            place_pct: 82,
            kept_mips_mb: 128,
            summary: format!("{} ({} MB) — Series X 1080p Quality ({} + TD1)", hw.gpu_name, hw.vram_mb, upscaler.to_uppercase()),
        }
    } else {
        RecommendedProfile {
            preset_id: "series-x-native",
            console: "series-x",
            upscaler,
            upscaler_mode: "native",
            frame_generator,
            frame_generation: "2x",
            dlss_preset: "E",
            texture_detail: 0,
            stream_budget: "default",
            place_pct: 85,
            kept_mips_mb: 256,
            summary: format!("{} ({} MB) — Series X Full Native ({} + Full Textures)", hw.gpu_name, hw.vram_mb, upscaler.to_uppercase()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock(vendor: GpuVendor, vram_mb: u64) -> HardwareInfo {
        HardwareInfo {
            gpu_name: "Mock GPU".to_owned(),
            vendor,
            vram_mb,
            cpu_threads: 16,
            ram_total_mb: 16384,
            ram_free_mb: 8192,
        }
    }

    #[test]
    fn recommends_dlss_stack() {
        let nv = recommend(&mock(GpuVendor::Nvidia, 8192));
        assert_eq!(nv.upscaler, "dlss");
        assert_eq!(nv.frame_generator, "dlss");
        assert_eq!(nv.preset_id, "series-s-smooth");
        assert_eq!(nv.stream_budget, "4000");
        assert_eq!(nv.place_pct, 78);

        let intel = recommend(&mock(GpuVendor::Intel, 12288));
        assert_eq!(intel.upscaler, "dlss");
        assert_eq!(intel.preset_id, "series-x-balanced");
    }

    #[test]
    fn vram_tiers_scale_safely() {
        assert_eq!(recommend(&mock(GpuVendor::Nvidia, 6144)).preset_id, "turbo-6gb");
        assert_eq!(recommend(&mock(GpuVendor::Nvidia, 8192)).preset_id, "series-s-smooth");
        assert_eq!(recommend(&mock(GpuVendor::Nvidia, 12288)).preset_id, "series-x-balanced");
        assert_eq!(recommend(&mock(GpuVendor::Nvidia, 16384)).preset_id, "series-x-native");
    }
}
