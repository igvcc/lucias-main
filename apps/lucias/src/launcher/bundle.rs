//! Self-extracting runtime bundle manager (`dlss/`, `streamline/`, `mfg/`, `shader-replace/`).
//!
//! When built with `LUCIAS_BUNDLE_DIR=<path>`, `build.rs` embeds a compressed archive of the
//! runtime DLLs and compiled DXIL shader replacements directly into the executable.
//! On startup:
//! 1. If sibling `dlss/` + `streamline/` already exist beside the executable, that folder is
//!    used directly with zero extraction overhead.
//! 2. Otherwise, the embedded bundle is unpacked once into `%LOCALAPPDATA%\Lucias\runtime\<hash>\`
//!    (verified by an atomic `.ready` marker file).

use std::io::Cursor;
use std::path::{Path, PathBuf};

const BUNDLE_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runtime_bundle.tar.gz"));
const BUNDLE_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/runtime_bundle.hash"));

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub dir: PathBuf,
    pub extracted: bool,
}

pub fn has_embedded_bundle() -> bool {
    !BUNDLE_BYTES.is_empty() && BUNDLE_HASH.trim() != "none"
}

pub fn bundle_size_mb() -> f64 {
    BUNDLE_BYTES.len() as f64 / (1024.0 * 1024.0)
}

/// Resolves the active runtime folder (`dlss/`, `streamline/`, `mfg/`, `shader-replace/`).
pub fn ensure_runtime(exe_dir: &Path) -> RuntimePaths {
    // Fast path: existing installation with DLLs already beside the binary.
    if exe_dir.join("dlss").is_dir() && exe_dir.join("streamline").is_dir() {
        return RuntimePaths { dir: exe_dir.to_path_buf(), extracted: false };
    }
    let bin_sub = exe_dir.join("bin");
    if bin_sub.join("dlss").is_dir() && bin_sub.join("streamline").is_dir() {
        return RuntimePaths { dir: bin_sub, extracted: false };
    }

    if !has_embedded_bundle() {
        return RuntimePaths { dir: exe_dir.to_path_buf(), extracted: false };
    }

    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| exe_dir.to_path_buf())
        .join("Lucias")
        .join("runtime")
        .join(BUNDLE_HASH.trim());

    let ready = base.join(".ready");
    if ready.is_file() {
        return RuntimePaths { dir: base, extracted: true };
    }

    if extract_archive(BUNDLE_BYTES, &base).is_ok() {
        let _ = std::fs::write(&ready, BUNDLE_HASH.trim());
        RuntimePaths { dir: base, extracted: true }
    } else {
        RuntimePaths { dir: exe_dir.to_path_buf(), extracted: false }
    }
}

pub fn extract_archive(bytes: &[u8], dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    let dec = flate2::read::GzDecoder::new(Cursor::new(bytes));
    let mut ar = tar::Archive::new(dec);
    ar.unpack(dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_archive_round_trips_nested_files() {
        let mut buf = Vec::new();
        {
            let enc = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::fast());
            let mut ar = tar::Builder::new(enc);
            let data = b"hello-dxil";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            ar.append_data(&mut h, "shader-replace/test.dxil", &data[..]).unwrap();
            ar.finish().unwrap();
        }
        let tmp = std::env::temp_dir().join(format!("lucias_bundle_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        extract_archive(&buf, &tmp).unwrap();
        let read = std::fs::read(tmp.join("shader-replace").join("test.dxil")).unwrap();
        assert_eq!(read, b"hello-dxil");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
