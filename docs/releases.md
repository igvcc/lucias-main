# Releases — Lucias (`igvcc/lucias-main`)

Official single-file Windows releases are published on [GitHub Releases](https://github.com/igvcc/lucias-main/releases).

## Which Binary Should I Download?

| File | Target CPU | Who It's For |
|---|---|---|
| **`Lucias-Universal.exe`** | `x86-64-v3` (AVX2) | **Most users** — works on any modern Intel or AMD CPU (2015+) on Windows 10/11. |
| **`Lucias-Zen3.exe`** | `znver3` | **AMD Ryzen 5000 / 7000 / 9000** CPUs for maximum single-thread & CPU-prep throughput. |

Both executables are **100% self-contained single-file builds** (~143 MB): double-click to open the built-in WebView2 Launcher GUI. On first run, the embedded DLSS-only runtime bundle (`dlss/`, `streamline/`, `mfg/`, `D3D12/`, `shader-replace/`, `SDL3.dll`) unpacks automatically to `%LOCALAPPDATA%\Lucias\runtime\`. **No game files are included** — you supply your own legally owned game folder.

---

## Changelog

### `v1.4.2` (Latest) — *Cache: REUSED (Zero Recompile)*
- **Zero-Freeze + Zero-Spill 8 GB VRAM Architecture**:
  - **Restored `stream_budget = 4000 MB`** for `Series S (Smooth)` (`0` pager refusals — completely eliminates 15–20 s world-streaming freezes caused by starving `g_mem_stream_pool_budget` below 3.8 GB) while lowering `place_pct` to **`74%`** on ≤ 9.5 GB GPUs (~250 MB extra headroom).
  - **Emergency Level-3 Texture Governor (`cardmem.rs`)**: When local VRAM exceeds the DXGI budget (`used > budget`) for >2 s, `DynamicGovernor` can now step to emergency mip band `3` (the coarsest of the 4 bands) to shed ~500–800 MB smoothly without starving the pager, and automatically recovers back to `2` once VRAM headroom returns.
  - **Automatic DLSS FG Step-Down (`3× → 2×`) & Real Resource Release (`slfg.rs`)**: Releases Streamline DLSS-G buffers (~400–600 MB) immediately when FG is turned off or VRAM exceeds budget (instead of holding `DLSSG_RETAIN_RESOURCES_WHEN_OFF`), and automatically steps `3×+ → 2×` after 4 s over DXGI budget.
  - **Zero-Spike Live `F10` DLSS Context Reset (`dlss.rs`)**: Releases the old DLSS feature (`FreeMemOnReleaseFeature=1`) *before* creating the new one and trims empty texture heaps (`keep_spares(0)`), eliminating the `+1.1 GB` VRAM spike on live resolution/upscaler changes.
  - **Zero Spare Heaps Over Budget (`cardmem.rs`)** + upstream `#5561` (`shadow.rs`: register carded copies in `CARDED` before publishing `entry.shadow`).

### `v1.4.1` — *Cache: REUSED (Zero Recompile)*
- **Performance & GPU Queue Gains**:
  - **5-Minute Sustained 30.11 Base FPS on Series S** (`soak-v141-5min` on RTX 3070: **+8.4% FPS** vs `v1.4.0`'s `27.78`, **-3.0 ms p99** `43.1 → 40.1 ms`, **-10.8% CPU prep** `5.00 → 4.46 ms`, **0 pager refusals**, **0 errors**).
  - **GPU `between lists` idle bubble cut from `8.46 ms → 5.95 ms`** and copy-queue wait cut from **`3.48 ms → 1.48 ms`**.
  - Deduplicated upload buffer retirement and single-lock `slots_showing_batch` (`#5399`), plus retiring removed/replaced shadows outside `BUFFERS.write()` (`#5470`).
- **Ray Tracing, Shadow & Flicker Fixes**:
  - **0.41% Series S Open-World Flicker** (down **-48.9%** vs `v1.4.0`'s `0.802%` and **-60.0%** vs baseline `1.025%`; static world walls/shadows show zero flicker).
  - Added pre-copy UAV barriers for destination AS and positions pool before `rt::copied` (`#5484`), plus `PERFORM_UPDATE` compatibility validation and intra-batch overlap UAV barriers (`#5464`) — verified with **0 RT validation errors** under D3D12 Debug Layer + DRED.
  - Shadow relay reference now retains unstored bytes when title memory is temporarily unwritable (`#5122`).
- **Memory Safety & Streaming Stability**:
  - DirectStorage `IDStorageFile` refcount retained across queued reads (`#5461`).
  - `xasync` retains completion `Queue` and callback before publishing terminal status (`#5490`), and `GameLicense` padding is explicitly zeroed with `FlatBytes` safety (`#5480`).
  - `descriptor::host::Shifts` owns its backing `ID3D12Resource` so staged clones never outlive the mapping (`#5488`).
  - `wcheap` ignores read-lock unlocks (`mode == 1`) so active write locks stay intact (`#5466`).
  - Unaligned stream shader `Bytecode` reads (`#5473`), Scaleform placement tag body fix (`#5332`), PE TLS directory in `VirtualSize == 0` sections (`#5386`), and queued retirement reporting on device loss (`#5469`).

### `v1.4.0` — *Cache: PARTIAL*
- **Performance Breakthroughs**:
  - **Fed-Heap Upload Coalescing (`LUCIAS_HEAP_COALESCE_GAP=4096`)**: Cuts `between lists` GPU idle bubbles by `5.5 ms/frame` (`13.95 → 8.46 ms`), raising GPU utilization from `78% → 90%`, **+10.8% avg base FPS** (`25.02 → 27.72`, `29.7` steady), and **-8.0 ms p99** on RTX 3070.
  - **Zero-Starvation 8 GB Streaming (`stream_budget=4000`)**: Fixed Quality & Ultra presets on 8 GB GPUs (`3200 → 4000 MB`), cutting Series X 1080p pager refusals by **765×–3,500×** (`90.5M → 86k` over 10 min), **+15.8% base FPS** (`24.48 → 28.34`, `Min 20.0`), **-47% CPU prep** (`8.58 → 4.56 ms`), and **-29% p99**.
  - **SSE2 Buffer Diff (`changed_runs_sse2`)**: Faster small-span (`16..31` B) and non-AVX2 x86-64 shadow buffer diffing.
- **Visual & D3D12 Correctness Fixes**:
  - **-21.8% to -58.9% Less Open-World Flicker** (Series S `1.025% → 0.802%`, Series X 1080p `0.421%`):
    - Zero-initialized RT/DS D3D12MA placement pool (`shim.cpp`), eliminating uninitialized placed render targets/depth stencils.
    - Enhanced-barrier `SyncAfter` promotion (`barriers.rs`, `id=1417`) for multi-list `ExecuteCommandLists` scopes.
    - Cross-queue sparse tile-mapping sync (`host.rs` & `sparse.rs`, `id=1047`) for both maps and unmaps.
  - **DXIL Shader Translator Fix**: Aligned unread sibling signature-row interpolation modes (`lower.rs`), fixing `3×` pixel shader `dxil.dll` validation failures.
- **100% Complete `F4` Mod Menu (120/120 Items Wired, Zero Stubs)**:
  - Implemented `Fire Ammo`, `Explosive Ammo`, and `Explosive Melee` using verified 1.0.2.1 natives; removed dead `misc.hide_hud` stub; added 3 persistent teleport slots.
- **Reliability & Upstream Sync**:
  - Torn-manifest save protection (`#5264` — incomplete save writes can never displace the last complete save).
  - Live auto-switching controller prompts (`DualShock ↔ Xbox ↔ KBM`, `#3135`), `B` labeled `Reload / Crouch / Back` (`#4885`), `rt_local_shadows` marked next-start (`#5260`), periodic dynamic descriptor-slot warnings (`#4967`), Scaleform sprite ID collision fix (`#5339`), and `LUCIAS_CARD_TIMES` whitespace parsing (`#5283`).
  - Verified with **5-min Series S**, **10-min Series X 1080p**, and **15-min bundled endurance soaks** (**0 MB VRAM/RAM leak, 0 stalls, 0 crashes**) + **1,375+ passing workspace unit tests**.

---

## Updating Without Recompiling Shaders

Drop the new `Lucias-Zen3.exe` / `Lucias-Universal.exe` into your existing `Lucias\` folder (keeping your existing `cache\`, `data\`, and `game-dir.txt`). Native Windows pipeline blobs are stored per adapter and driver version (`cache\pipelines\blobs-windows-v1-<adapter>-<driver>-plain`), so driver updates automatically keep caches clean without colliding.

## Verifying a Download

Every GitHub Release lists the SHA-256 checksums of both binaries. Verify in PowerShell:

```powershell
Get-FileHash .\Lucias-Universal.exe -Algorithm SHA256
Get-FileHash .\Lucias-Zen3.exe -Algorithm SHA256
```
