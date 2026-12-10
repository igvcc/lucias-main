//! Process-wide state the implementations need.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static MAIN_IMAGE_BASE: AtomicUsize = AtomicUsize::new(0);

/// Records where the title's main image is mapped. The title expects
/// `GetModuleHandle(NULL)` and friends to return this, not our own exe.
pub fn set_main_image(base: usize) {
    MAIN_IMAGE_BASE.store(base, Ordering::Release);
}

pub fn main_image() -> Option<usize> {
    match MAIN_IMAGE_BASE.load(Ordering::Acquire) {
        0 => None,
        base => Some(base),
    }
}

/// The `SizeOfImage` of the image mapped at `base`.
pub(crate) fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

/// Original file of each title image we mapped, by base address.
static IMAGE_PATHS: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());

/// Records the file a title image was mapped from: the title asks for its
/// own path (`GetModuleFileName`) to find its data, and must not get our
/// cache copy.
pub fn set_image_path(base: usize, path: &Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|(b, _)| *b != base);
    paths.push((base, path));
}

/// Forgets a title image that was unmapped again.
pub fn forget_image(base: usize) {
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|(b, _)| *b != base);
}

pub fn image_path(base: usize) -> Option<PathBuf> {
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|(b, _)| *b == base)
        .map(|(_, p)| p.clone())
}

/// The title image whose original file is called `file` (any case).
pub fn image_named(file: &str) -> Option<usize> {
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|(_, p)| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(file)))
        .map(|(b, _)| *b)
}

/// Maps a title DLL the title loads itself (`LoadLibrary`) and returns its
/// base; `Ok(None)` if `file` is not one of the title's DLLs.
pub type TitleDllLoader = Box<dyn Fn(&str) -> Result<Option<usize>, String> + Send + Sync>;

static TITLE_DLL_LOADER: std::sync::OnceLock<TitleDllLoader> = std::sync::OnceLock::new();

/// Set once, by whoever mapped the title (it knows the folders and the
/// resolver); later calls are ignored.
pub fn set_title_dll_loader(loader: TitleDllLoader) {
    let _ = TITLE_DLL_LOADER.set(loader);
}

pub fn load_title_dll(file: &str) -> Result<Option<usize>, String> {
    TITLE_DLL_LOADER.get().map_or(Ok(None), |load| load(file))
}

/// What the title's manifest (`MicrosoftGame.config` beside its executable)
/// says about it, and where its persistent local storage lives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Title {
    pub id: u32,
    /// The store's product id (empty if the manifest has none).
    pub store_id: String,
    /// Persistent local storage: our folder for it and the title's quota.
    /// Game saves live beside it ([`Title::saves`]).
    pub storage: PathBuf,
    pub storage_bytes: u64,
}

impl Title {
    /// Id, store id and storage quota from the manifest (zero or empty
    /// where it has none); the storage folder is left for the caller.
    pub fn from_manifest(text: &str) -> Title {
        let elements = elements(text);
        let get = |path: &str| {
            elements
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, text)| text.as_str())
        };
        // The manifest may spell the id with a `0x` prefix or with spaces
        // inside it (`0x0000 1234`); both used to fail the parse and the
        // title silently became id 0.
        let id = get("Game/TitleId").and_then(|v| {
            let digits: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            let digits = digits
                .strip_prefix("0x")
                .or_else(|| digits.strip_prefix("0X"))
                .unwrap_or(&digits);
            u32::from_str_radix(digits, 16).ok()
        });
        let storage_mb = get("Game/PersistentLocalStorage/SizeMB").and_then(|v| v.parse().ok());
        Title {
            id: id.unwrap_or(0),
            store_id: get("Game/StoreId").unwrap_or_default().to_owned(),
            storage: PathBuf::new(),
            storage_bytes: storage_mb.unwrap_or(0) << 20,
        }
    }

    /// Where game saves live: next to persistent local storage, under the
    /// data directory, never the cache.
    pub fn saves(&self) -> PathBuf {
        self.storage.with_file_name("saves")
    }

    /// The layer's settings file for the title (`crate::settings`): beside
    /// the saves.
    pub fn settings_file(&self) -> PathBuf {
        self.storage.with_file_name("settings.ini")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `TitleId` spelled with a `0x` prefix (or with spaces inside it) is
    /// still the id it names, not 0.
    #[test]
    fn a_prefixed_or_spaced_title_id_is_the_id_it_names() {
        let prefixed = Title::from_manifest("<Game><TitleId>0x00001234</TitleId></Game>");
        assert_eq!(prefixed.id, 0x1234);
        assert_eq!(format!("{:08X}", prefixed.id), "00001234");

        let spaced = Title::from_manifest("<Game><TitleId>0x0000 1234</TitleId></Game>");
        assert_eq!(spaced.id, 0x1234);

        // A well-formed manifest is unchanged.
        let plain = Title::from_manifest("<Game><TitleId>00001234</TitleId></Game>");
        assert_eq!(plain.id, 0x1234);

        // A body that is not hex at all still leaves the id 0.
        let junk = Title::from_manifest("<Game><TitleId>not hex</TitleId></Game>");
        assert_eq!(junk.id, 0);
    }
}

/// Each element of an XML text as its path from the root (`Game/TitleId`)
/// and its trimmed text up to the first child, the predefined entities
/// decoded; comments, CDATA sections, declarations and attributes are
/// skipped.
fn elements(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut path: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| e + 3)
        } else {
            rest.find('>').map(|e| e + 1)
        };
        let Some(end) = end else { break };
        let tag = &rest[1..end - 1];
        rest = &rest[end..];
        if tag.starts_with(['!', '?']) {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if let Some(at) = path.iter().rposition(|n| *n == name.trim()) {
                path.truncate(at);
            }
            continue;
        }
        let closed = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        path.push(name);
        let body = rest[..rest.find('<').unwrap_or(rest.len())].trim();
        let body = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
            .iter()
            .fold(body.to_owned(), |b, (entity, c)| b.replace(entity, c));
        out.push((path.join("/"), body));
        if closed {
            path.pop();
        }
    }
    out
}

static TITLE: Mutex<Option<Title>> = Mutex::new(None);

pub fn set_title(title: Title) {
    *TITLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(title);
}

/// The running title; the default (id 0, no storage) until set.
pub fn title() -> Title {
    TITLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Gives the process the console's millisecond timers. Titles pace
/// themselves with short waits (the title's audio mixer sleeps
/// about 4 ms per 5.3 ms block) and cannot tune the timer on the console;
/// a desktop process waits in 15.6 ms ticks unless it asks for finer ones,
/// and Windows 11 drops that request while the window is hidden unless the
/// process opts out. Process-wide, for the whole run.
pub fn use_console_timers() {
    use windows_sys::Win32::Media::timeBeginPeriod;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation,
    };
    let keep = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // SAFETY: plain process settings; `keep` outlives the call.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const keep).cast(),
            size_of_val(&keep) as u32,
        );
        timeBeginPeriod(1);
    }
    apply_subms_timer();
    apply_core_pinning();
}

/// `LUCIAS_TIMER_US=<500..15000>` (opt-in, off by default): requests finer than
/// 1 ms Windows timer resolution via `ntdll!NtSetTimerResolution` (e.g. `500`
/// for 0.5 ms) to tighten short title `Sleep(1)`/`Sleep(2)` and Reflex pacing.
fn apply_subms_timer() {
    let Ok(raw) = std::env::var("LUCIAS_TIMER_US") else { return };
    let Ok(us) = raw.trim().parse::<u32>() else { return };
    let units_100ns = us.clamp(500, 15_000) * 10;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    type NtSetTimerResolutionFn = unsafe extern "system" fn(u32, u8, *mut u32) -> i32;
    // SAFETY: ntdll is always loaded; NtSetTimerResolution is a stable NT syscall stub.
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        if ntdll.is_null() {
            return;
        }
        let proc = GetProcAddress(ntdll, c"NtSetTimerResolution".as_ptr().cast());
        if let Some(f) = proc {
            let set_res: NtSetTimerResolutionFn = std::mem::transmute(f);
            let mut actual = 0u32;
            let status = set_res(units_100ns, 1, &mut actual);
            tracing::info!(
                asked_us = units_100ns / 10,
                actual_us = actual / 10,
                status,
                "Lucia's: sub-ms timer resolution (LUCIAS_TIMER_US)"
            );
        }
    }
}

/// `LUCIAS_CORES=ccd` or `<hex/dec mask>` (opt-in, off by default): pins the
/// process to the first L3 cache CCD (e.g. CCD0 on Ryzen 9 5900X: 6 cores /
/// 12 threads) to eliminate cross-CCD Infinity Fabric L3 cache misses.
fn apply_core_pinning() {
    let Ok(raw) = std::env::var("LUCIAS_CORES") else { return };
    let val = raw.trim().to_ascii_lowercase();
    if val.is_empty() || val == "0" || val == "off" {
        return;
    }
    let mask: usize = if val == "ccd" || val == "ccd0" {
        first_l3_ccd_mask().unwrap_or(0)
    } else if let Some(hex) = val.strip_prefix("0x") {
        usize::from_str_radix(hex, 16).unwrap_or(0)
    } else {
        val.parse::<usize>().unwrap_or(0)
    };
    if mask == 0 {
        return;
    }
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessAffinityMask};
    // SAFETY: valid process pseudo-handle and non-zero affinity mask.
    let ok = unsafe { SetProcessAffinityMask(GetCurrentProcess(), mask) };
    tracing::info!(
        mask = format_args!("{mask:#x}"),
        ok = ok != 0,
        "Lucia's: process CPU affinity pinned (LUCIAS_CORES={val})"
    );
}

/// Returns the affinity mask of the first L3 cache group (CCD0 on dual-CCD
/// Ryzen CPUs), or `None` if the topology has only a single L3 cache.
fn first_l3_ccd_mask() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationCache, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    let mut len = 0u32;
    // SAFETY: first call queries required byte length.
    unsafe { GetLogicalProcessorInformationEx(RelationCache, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: buffer is `len` bytes as requested.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(RelationCache, buf.as_mut_ptr().cast(), &mut len)
    };
    if ok == 0 {
        return None;
    }
    let mut l3_masks: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    while offset + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= len as usize {
        // SAFETY: `offset` advances by `info.Size` within `buf[..len]`.
        let info = unsafe {
            &*buf
                .as_ptr()
                .add(offset)
                .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()
        };
        if info.Size == 0 {
            break;
        }
        // SAFETY: `RelationCache` union member is active.
        let cache = unsafe { &info.Anonymous.Cache };
        if cache.Level == 3 {
            let m = unsafe { cache.Anonymous.GroupMask.Mask };
            if m != 0 && !l3_masks.contains(&m) {
                l3_masks.push(m);
            }
        }
        offset += info.Size as usize;
    }
    if l3_masks.len() >= 2 {
        l3_masks.into_iter().next()
    } else {
        None
    }
}
