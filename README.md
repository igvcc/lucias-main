# Lucias

**Unified Single-File Launcher & Xbox Series Runtime for Windows (`v1.4.0`)**

Lucias combines a native Windows GUI Launcher (WebView2) and a high-performance Xbox Series translation/runtime engine into a single portable executable — featuring **NVIDIA DLSS SuperSampling**, **Streamline Frame Generation (2×–6×)**, **NVIDIA Reflex**, **Remote Play (iPhone / Web)**, an **in-game `F10` settings overlay**, an **`F9` performance HUD**, and a **100%-wired `F4` Mod Menu**.

---

## Key Features

- **Single-File Unified Launcher & Engine**: Double-click to open the built-in Launcher GUI, or invoke via CLI (`lucias.exe run ...`).
- **Pure NVIDIA DLSS Stack**:
  - **NVIDIA DLSS SuperSampling** (Preset E CNN `0.46 ms/f` or Transformer Preset M)
  - **DLSS Frame Generation** via NVIDIA Streamline + MFG Unlocker (`2×`, `3×`, up to `6×`) with a dedicated present queue for even frame pacing
  - **NVIDIA Reflex** low-latency pacing (`On` / `Boost`)
- **Built-in System Doctor & 1-Click Fixes**:
  - **1-Click NVIDIA 2048 MiB Shader Heap Fix** (`lucias.exe nv-profile --mb 2048`) to prevent `0x887A0005` GPU Device Lost crashes
  - **Windows TDR Timeout Helper** (`lucias.exe tdr --delay 10`)
  - **1-Click Clear Shader Cache** (preserves all save data)
  - **1-Click Save Backup** & live **Session Avg FPS** readout
- **Remote Play (iPhone / Web)**:
  - Optional On/Off toggle directly in Quick Settings
  - Configurable resolution (`720p` / `1080p`) and FPS (`30` / `60`) with live QR code, link, and PIN
- **In-Game Overlays & Hotkeys**:
  - **`F10`** — Live graphics, upscaling, frame generation, controller (`Reload / Crouch / Back` on `B`), and HUD settings
  - **`F4`** — Mod Menu (**120/120 items wired, zero stubs**: Fire Ammo, Explosive Ammo, Explosive Melee, wardrobe/outfit controls, 3 persistent teleport slots, vehicle/weather/time/world controls)
  - **`F9`** — Performance HUD (FPS, frame time, p99, VRAM, CPU%)
  - **`F7`** — Toggle First-Person view on foot and in vehicles
  - **`F12`** — Instant native full-resolution PNG screenshots
- **Performance, Visual & Stability Optimizations (`v1.4.0`)**:
  - **Fed-Heap Upload Coalescing (`LUCIAS_HEAP_COALESCE_GAP=4096`)**: **+10.8% base FPS** (`25.0 → 27.7 avg` / `29.7 steady` on RTX 3070), **-8.0 ms p99**, cutting `between lists` GPU idle bubbles by `5.5 ms/frame`
  - **Zero-Starvation 8 GB Streaming (`stream_budget=4000`)**: Eliminates 90M+ Series X pager refusals on 8 GB GPUs (**+15.8% Series X 1080p FPS**, **-47% CPU prep**, verified over a 10-minute continuous soak with 0 MB leak)
  - **D3D12 Barrier & RT/DS Pool Fixes**: Zero-initialized RT/DS placement pool, enhanced-barrier `SyncAfter` promotion (`id=1417`), and cross-queue sparse tile-mapping sync (`id=1047`) — reducing open-world pixel flicker by **-21.8% to -58.9%**
  - **88% `LUCIAS_VRAM_GUARD`** + Selective Hot-Shader Prewarm (`LUCIAS_HOT_PREWARM=1`)
  - **AVX2 & SSE2** buffer-diff (`changed_runs_avx2` / `changed_runs_sse2`) and BCPack texture decompression
  - **Torn-Manifest Save Protection**: Incomplete save writes can never displace the last complete save
  - **Live Controller Auto-Prompts**: Automatic DualShock / Xbox / KBM prompt switching

---

## Quick Start

1. **Download one binary** from the [Releases](https://github.com/igvcc/lucias-main/releases) page:
   - **`Lucias-Universal.exe`** — Any modern x86-64-v3 (AVX2) Intel or AMD CPU
   - **`Lucias-Zen3.exe`** — Optimized for AMD Ryzen 5000 / 7000 / 9000 (`-C target-cpu=znver3`)
2. Double-click the `.exe` to open the Launcher GUI.
3. Click **Select Game Folder** and point to the directory containing your legally owned console title executable.
4. Click **Auto-Optimize for My PC** (or pick a 1-click preset: *Series S Smooth*, *Series X Balanced*, *Series X Native*, or *Turbo 6 GB*).
5. *(Recommended for NVIDIA GPUs)* Open **Doctor** → click **⚡ Fix NVIDIA 2048 MB Heap** once to prevent `0x887A0005` Device Lost errors.
6. Click **▶ PLAY**.

---

## Verified Benchmarks (RTX 3070 8 GB + Ryzen 9 5900X, 1080p)

| Profile / Run | Duration | Avg Base FPS (Steady / Peak) | Avg p99 | CPU Prep | Peak VRAM | Leaks / Errors |
| --- | --- | --- | --- | --- | --- | --- |
| **Series S Smooth (`TD=2`, `4000 MB`)** | 5 min soak | **27.78** (`28.7` / `32.6` → ~86 FG 3×) | **43.1 ms** | **5.00 ms** | 6,334 / 7,055 MB | **0 MB leak, 0 errors** |
| **Series X Balanced (`TD=1`, `4000 MB`)** | 10 min soak | **27.71** (`28.4` / `31.3` → ~85 FG 3×) | **45.7 ms** | **4.33 ms** | 6,786 / 7,055 MB | **0 MB leak, 0 errors** |
| **Bundled `Lucias-Zen3.exe` Endurance** | 15 min soak | **24.72** (`Min 19.4` / `Peak 32.9`) | **48.6 ms** | **5.67 ms** | 6,471 / 7,053 MB | **0 MB leak, 0 errors** |

---

## Building from Source

### Prerequisites
- Windows 10/11 (x64)
- Rust toolchain (pinned in [`rust-toolchain.toml`](rust-toolchain.toml), Rust 1.88+)
- MSVC Build Tools (Visual Studio 2022 C++ workload) & Windows SDK (`dxc.exe`)

### Build Commands

```powershell
# Type-check entire workspace
cargo check --workspace --all-targets

# Run all 1,375+ unit tests
cargo test --workspace

# Build Universal x86-64-v3 release binary
$env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
cargo build --release -p lucias

# Build AMD Zen 3 (Ryzen 5000/7000/9000) optimized binary
$env:RUSTFLAGS = "-C target-cpu=znver3"
cargo build --release -p lucias
```

*(Optional)* To embed your local runtime DLLs (`dlss/`, `streamline/`, `mfg/`, `D3D12/`, `shader-replace/`) into a single self-extracting executable, set `LUCIAS_BUNDLE_DIR` before building:

```powershell
$env:LUCIAS_BUNDLE_DIR = "path\to\your\bin"
cargo build --release -p lucias
```

---

## CLI & QA Usage

```text
lucias.exe [OPTIONS] [COMMAND]

Commands:
  launcher     Open the built-in Lucias Launcher GUI (default when double-clicked)
  run          Prepare, map, and run a title executable (--execute)
  config       Inspect active environment paths (LUCIAS_GAME_DIR, LUCIAS_CACHE_DIR, LUCIAS_DATA_DIR)
  nv-profile   Inspect or set NVIDIA's shader heap (1024 or 2048 MiB, requires Administrator)
  tdr          Inspect or configure Windows GPU timeout (TdrDelay / TdrDdiDelay)
  translate    Offline shader translation & Microsoft dxil.dll validation (--validate --pipelines)
  census       Audit PE imports against runtime coverage (--missing)
  zip-logs     Bundle latest logs and settings into a ZIP for troubleshooting
```

---

## Documentation

- [`docs/GUIDE.md`](docs/GUIDE.md) — Complete user guide, presets, overlays, and Doctor walkthrough
- [`docs/faq.md`](docs/faq.md) — Frequently asked questions
- [`docs/setup-and-quickstart.md`](docs/setup-and-quickstart.md) — Detailed setup & CLI quickstart
- [`docs/controls-and-input.md`](docs/controls-and-input.md) — Keyboard/mouse bindings, controller chords, and `controls.ini`
- [`docs/troubleshooting-and-crashes.md`](docs/troubleshooting-and-crashes.md) — Crash codes (`0x887A0005`, `-1073741515`), VRAM, and log triage
- [`docs/environment-variables.md`](docs/environment-variables.md) — Full `LUCIAS_*` environment variable reference
- [`docs/releases.md`](docs/releases.md) — Release history & `v1.4.0` changelog

---

## Repository Layout

| Directory | Description |
| --- | --- |
| `apps/lucias` | Unified GUI Launcher + CLI entrypoint, hooks, mods, advisor, and `nv-profile`/`tdr` tools |
| `crates/lucias-core` | Core configuration, logging, policy, and i18n |
| `crates/lucias-gpu` | D3D12 translation, DLSS/Streamline FG, shader/pipeline cache, VRAM management, Remote Play |
| `crates/lucias-hle` | High-level console OS/DirectStorage/GameInput/audio/save-safety/settings emulation |
| `crates/lucias-shader` | Console shader IR & DXIL translator |
| `crates/lucias-loader` | PE loader, call hooks, and console instruction handlers |
| `crates/lucias-menu` | In-game `F4` Mod Menu model, renderer, and persistent actions |
| `crates/lucias-formats` | Texture/audio/Scaleform decoders (BCPack AVX2, XMA2, Opus, GFX) |
| `crates/lucias-game` | Game settings schema and definitions |
| `crates/lucias-pe` / `lucias-pipeline` / `lucias-tracy` | PE utilities, pipeline manifests, and optional Tracy profiling |
| `scripts/qa` | 5-layer real QA harness (`run-offline-audit.ps1`, `run-live-qa.ps1`, `qa_analyze.py`) |
| `shaders/` | Replacement HLSL shaders compiled at build time via `dxc` |
| `docs/` | Guides, environment variables, controls, troubleshooting, and FAQ |

---

## License

Licensed under **GPL-3.0-or-later**. See [`LICENSE`](LICENSE) for details. No proprietary game files or third-party binary DLLs are included in this repository.
