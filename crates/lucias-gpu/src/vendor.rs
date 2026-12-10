//! Early GPU vendor detection and single-source vendor capability gating.
//!
//! `lucias run` and Streamline (`crate::slfg`) need to know the host GPU vendor
//! *before* the D3D12 host device exists: `fg_backend` and `mfg_unlocker`
//! are translated into `LUCIAS_*` environment variables before device creation,
//! and Streamline must be initialized before `D3D12CreateDevice`.
//!
//! [`detected`] therefore probes DXGI using the same high-performance adapter
//! order as [`crate::host::create_host_device`] without creating a D3D12
//! device, caching the result in a `OnceLock`. Once the D3D12 host device is
//! created, [`set_device_adapter`] records the exact selected adapter so later
//! queries always agree even if multi-GPU fallback picked another card.
//!
//! If adapter detection fails (`GpuVendor::Other`), [`locked_for`] never locks
//! any option so a working feature is never hidden by a probe failure.

use std::sync::OnceLock;

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_REMOTE,
    DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    IDXGIAdapter1, IDXGIFactory1, IDXGIFactory4, IDXGIFactory6,
};

/// PCI vendor IDs reported by DXGI.
pub const VENDOR_NVIDIA: u32 = 0x10DE;
pub const VENDOR_AMD: u32 = 0x1002;
pub const VENDOR_INTEL: u32 = 0x8086;

/// Coarse GPU vendor classification for vendor-specific option gating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl GpuVendor {
    /// Human-readable vendor label for log lines.
    pub fn label(self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Amd => "AMD",
            GpuVendor::Intel => "Intel",
            GpuVendor::Other => "unknown",
        }
    }
}

/// Detected host GPU identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedGpu {
    pub vendor: GpuVendor,
    pub name: String,
    pub vendor_id: u32,
}

/// Hardware vendor requirement for an option or choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requirement {
    NvidiaOnly,
    AmdOnly,
}

static PROBED: OnceLock<DetectedGpu> = OnceLock::new();
static OVERRIDE: OnceLock<DetectedGpu> = OnceLock::new();

/// Classifies a DXGI adapter by `VendorId` and description.
///
/// Under Wine/DXVK, an NVIDIA card can be reported with AMD's vendor ID
/// (`0x1002`) when `dxgi.hideNvidiaGpu` is off; the description keeps the
/// card's `"NVIDIA"` name, so it is classified as [`GpuVendor::Nvidia`] rather
/// than [`GpuVendor::Amd`] (#3541).
pub fn classify_vendor(vendor_id: u32, description: &str) -> GpuVendor {
    match vendor_id {
        VENDOR_NVIDIA => GpuVendor::Nvidia,
        VENDOR_AMD if description.to_ascii_uppercase().contains("NVIDIA") => GpuVendor::Nvidia,
        VENDOR_AMD => GpuVendor::Amd,
        VENDOR_INTEL => GpuVendor::Intel,
        _ => GpuVendor::Other,
    }
}

fn description_name(desc: &DXGI_ADAPTER_DESC1) -> String {
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    String::from_utf16_lossy(&desc.Description[..end]).trim().to_owned()
}

/// Returns the index of the first non-software, non-remote adapter in `listed`,
/// matching `host::create_host_device`'s high-performance preference order.
fn first_hardware_index(listed: &[Option<DXGI_ADAPTER_DESC1>]) -> Option<usize> {
    let skip_flags = (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32;
    listed
        .iter()
        .position(|desc| desc.is_some_and(|d| (d.Flags & skip_flags) == 0))
}

fn probe_dxgi() -> DetectedGpu {
    // SAFETY: standard DXGI factory creation and read-only adapter enumeration.
    unsafe {
        let mut listed = Vec::new();
        if let Ok(factory) = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) {
            while let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                listed.len() as u32,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            ) {
                listed.push(adapter.GetDesc1().ok());
            }
        }
        let desc = first_hardware_index(&listed)
            .and_then(|idx| listed[idx])
            .or_else(|| {
                let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
                let skip_flags = (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32;
                let mut fallback = None;
                for idx in 0..32 {
                    let Ok(adapter) = factory.EnumAdapters1(idx) else {
                        break;
                    };
                    let Ok(d) = adapter.GetDesc1() else {
                        continue;
                    };
                    if (d.Flags & skip_flags) == 0 {
                        return Some(d);
                    }
                    fallback.get_or_insert(d);
                }
                fallback
            });
        match desc {
            Some(d) => {
                let name = description_name(&d);
                let vendor = classify_vendor(d.VendorId, &name);
                DetectedGpu {
                    vendor,
                    name,
                    vendor_id: d.VendorId,
                }
            }
            None => DetectedGpu {
                vendor: GpuVendor::Other,
                name: String::new(),
                vendor_id: 0,
            },
        }
    }
}

/// Records the adapter that actually created the host D3D12 device.
pub(crate) fn set_device_adapter(vendor_id: u32, name: String) {
    let vendor = classify_vendor(vendor_id, &name);
    let _ = OVERRIDE.set(DetectedGpu {
        vendor,
        name,
        vendor_id,
    });
}

/// Looks up and records the adapter matching `luid` for the fallback D3D12 device path.
pub(crate) fn set_device_luid(luid: windows::Win32::Foundation::LUID) {
    // SAFETY: standard DXGI lookup by adapter LUID.
    let desc = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .ok()
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(luid).ok())
            .and_then(|a| a.GetDesc1().ok())
    };
    if let Some(d) = desc {
        set_device_adapter(d.VendorId, description_name(&d));
    }
}

/// Returns the detected host GPU (cached after the first DXGI probe).
pub fn detected() -> &'static DetectedGpu {
    OVERRIDE
        .get()
        .unwrap_or_else(|| PROBED.get_or_init(probe_dxgi))
}

/// Returns the detected host GPU vendor.
pub fn vendor() -> GpuVendor {
    detected().vendor
}

/// Returns the detected host GPU adapter name (or empty string if unknown).
pub fn adapter_name() -> &'static str {
    &detected().name
}

/// Whether `req` is locked (disabled) on `vendor`.
///
/// [`GpuVendor::Other`] never locks anything so a probe failure cannot disable
/// a feature on hardware that supports it.
pub fn locked_for(req: Requirement, vendor: GpuVendor) -> bool {
    match (req, vendor) {
        (_, GpuVendor::Other) => false,
        (Requirement::NvidiaOnly, GpuVendor::Nvidia) => false,
        (Requirement::NvidiaOnly, GpuVendor::Amd | GpuVendor::Intel) => true,
        (Requirement::AmdOnly, GpuVendor::Amd) => false,
        (Requirement::AmdOnly, GpuVendor::Nvidia | GpuVendor::Intel) => true,
    }
}

/// Vendor requirement for a `SETTINGS` key (`settings.rs`), if any.
pub fn setting_requirement(key: &str) -> Option<Requirement> {
    match key {
        "reflex" | "nvapi_cvv" => Some(Requirement::NvidiaOnly),
        "antilag2" => Some(Requirement::AmdOnly),
        _ => None,
    }
}

/// Vendor requirement for a `STARTS` key (`settings/extra.rs`), if any.
pub fn start_requirement(key: &str) -> Option<Requirement> {
    match key {
        "mfg_unlocker" | "fg_backend" => Some(Requirement::NvidiaOnly),
        _ => None,
    }
}

/// Vendor requirement for a specific choice of a setting key, if any.
pub fn choice_requirement(key: &str, choice: &str) -> Option<Requirement> {
    if matches!(key, "upscaler" | "frame_generator") && choice.eq_ignore_ascii_case("dlss") {
        Some(Requirement::NvidiaOnly)
    } else {
        None
    }
}

/// Returns the unsatisfied requirement if `key` in `SETTINGS` is locked on `vendor`.
pub fn setting_locked(key: &str, vendor: GpuVendor) -> Option<Requirement> {
    let req = setting_requirement(key)?;
    locked_for(req, vendor).then_some(req)
}

/// Returns the unsatisfied requirement if `key` in `STARTS` is locked on `vendor`.
pub fn start_locked(key: &str, vendor: GpuVendor) -> Option<Requirement> {
    let req = start_requirement(key)?;
    locked_for(req, vendor).then_some(req)
}

/// Returns the unsatisfied requirement if `(key, choice)` is locked on `vendor`.
pub fn choice_locked(key: &str, choice: &str, vendor: GpuVendor) -> Option<Requirement> {
    let req = choice_requirement(key, choice)?;
    locked_for(req, vendor).then_some(req)
}

/// Convenience helper: whether NVIDIA-only options are locked on the host GPU.
pub fn nvidia_locked() -> bool {
    locked_for(Requirement::NvidiaOnly, vendor())
}

/// Convenience helper: whether AMD-only options are locked on the host GPU.
pub fn amd_locked() -> bool {
    locked_for(Requirement::AmdOnly, vendor())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_pci_vendors_and_dxvk_spoofed_nvidia() {
        assert_eq!(classify_vendor(VENDOR_NVIDIA, "NVIDIA GeForce RTX 4070"), GpuVendor::Nvidia);
        assert_eq!(classify_vendor(VENDOR_AMD, "AMD Radeon RX 6600"), GpuVendor::Amd);
        assert_eq!(classify_vendor(VENDOR_AMD, "NVIDIA GeForce GTX 1080 Ti"), GpuVendor::Nvidia);
        assert_eq!(classify_vendor(VENDOR_INTEL, "Intel(R) Arc(TM) A770 Graphics"), GpuVendor::Intel);
        assert_eq!(classify_vendor(0x1414, "Microsoft Basic Render Driver"), GpuVendor::Other);
        assert_eq!(classify_vendor(0, ""), GpuVendor::Other);
    }

    #[test]
    fn first_hardware_index_skips_software_and_remote_adapters() {
        let sw = DXGI_ADAPTER_DESC1 {
            Flags: DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32,
            VendorId: 0x1414,
            ..Default::default()
        };
        let remote = DXGI_ADAPTER_DESC1 {
            Flags: DXGI_ADAPTER_FLAG_REMOTE.0 as u32,
            VendorId: 0x1414,
            ..Default::default()
        };
        let amd = DXGI_ADAPTER_DESC1 {
            VendorId: VENDOR_AMD,
            ..Default::default()
        };
        assert_eq!(first_hardware_index(&[Some(sw), None, Some(remote), Some(amd)]), Some(3));
        assert_eq!(first_hardware_index(&[Some(sw), Some(remote)]), None);
        assert_eq!(first_hardware_index(&[]), None);
    }

    #[test]
    fn capability_table_gates_by_vendor_and_never_locks_unknown() {
        let nvidia_settings = ["reflex", "nvapi_cvv"];
        let nvidia_starts = ["mfg_unlocker", "fg_backend"];
        let neutral_settings = ["upscaler", "frame_generator", "upscaler_sharpening", "resolution"];
        let neutral_starts = ["perf_overlay", "display_mode", "console"];

        for key in nvidia_settings {
            assert_eq!(setting_locked(key, GpuVendor::Amd), Some(Requirement::NvidiaOnly));
            assert_eq!(setting_locked(key, GpuVendor::Intel), Some(Requirement::NvidiaOnly));
            assert_eq!(setting_locked(key, GpuVendor::Nvidia), None);
            assert_eq!(setting_locked(key, GpuVendor::Other), None);
        }

        for key in nvidia_starts {
            assert_eq!(start_locked(key, GpuVendor::Amd), Some(Requirement::NvidiaOnly));
            assert_eq!(start_locked(key, GpuVendor::Intel), Some(Requirement::NvidiaOnly));
            assert_eq!(start_locked(key, GpuVendor::Nvidia), None);
            assert_eq!(start_locked(key, GpuVendor::Other), None);
        }

        assert_eq!(setting_locked("antilag2", GpuVendor::Nvidia), Some(Requirement::AmdOnly));
        assert_eq!(setting_locked("antilag2", GpuVendor::Intel), Some(Requirement::AmdOnly));
        assert_eq!(setting_locked("antilag2", GpuVendor::Amd), None);
        assert_eq!(setting_locked("antilag2", GpuVendor::Other), None);

        for key in ["upscaler", "frame_generator"] {
            assert_eq!(choice_locked(key, "dlss", GpuVendor::Amd), Some(Requirement::NvidiaOnly));
            assert_eq!(choice_locked(key, "DLSS", GpuVendor::Intel), Some(Requirement::NvidiaOnly));
            assert_eq!(choice_locked(key, "dlss", GpuVendor::Nvidia), None);
            assert_eq!(choice_locked(key, "dlss", GpuVendor::Other), None);
            assert_eq!(choice_locked(key, "fsr", GpuVendor::Amd), None);
            assert_eq!(choice_locked(key, "fsr", GpuVendor::Nvidia), None);
        }

        for v in [GpuVendor::Nvidia, GpuVendor::Amd, GpuVendor::Intel, GpuVendor::Other] {
            for key in neutral_settings {
                assert_eq!(setting_locked(key, v), None);
            }
            for key in neutral_starts {
                assert_eq!(start_locked(key, v), None);
            }
        }
    }
}
