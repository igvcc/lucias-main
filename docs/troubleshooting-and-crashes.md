# Troubleshooting, Exit Codes & Crash Address Self-Diagnosis

Use this guide to diagnose any startup error, exit code, or mid-game crash in seconds using `Lucias\logs\play.log` and `Lucias\data\7952987A\crashes.log`.

---

## 1. Quick Exit Code Lookup Table

| Exit Code (Decimal) | Hex Code | Meaning | Primary Fix |
|---|---|---|---|
| **`-2005270523`** | `0x887A0005` | `DXGI_ERROR_DEVICE_REMOVED` (GPU hung / driver reset) | **NVIDIA:** Run `lucias.exe nv-profile --mb 2048` (or `1024`) as Admin.<br>**AMD / Low VRAM:** Use `series-s.cmd`, lower `stream_budget`, delete `Lucias\cache`. |
| **`-2005270522`** | `0x887A0006` | `DXGI_ERROR_DEVICE_HUNG` | See section 2A. Include the removal reason and DRED output from `play.log` when reporting the hang. |
| **`-1073741819`** | `0xC0000005` | Access violation | If `crashes.log` names `amdxc64.dll` during shader compilation on Windows Radeon, see section 2B for the AMD build. |
| **`-1073741515`** | `0xC0000135` | `STATUS_DLL_NOT_FOUND` (missing runtime DLL) | Install **Microsoft Visual C++ 2015–2022 Redistributable (x64)** and run a bundled `Lucias-Universal.exe` / `Lucias-Zen3.exe` (or keep `SDL3.dll` beside your custom build). |
| **`-1073740791`** | `0xC0000409` | Intentional abort (`WaterTarget: no host copy of the texture; stopping`) | **Laptops/Dual-GPU:** Force `Lucias.exe` to **High Performance GPU** in Windows Graphics Settings.<br>**8 GB GPUs:** Use Series S Smooth preset (`stream_budget = 4000` or `2800` on 6 GB). |
| **`78`** | `0x4E` | lucias's own stop: the GPU has no DirectX ray tracing (`host device: unsupported GPU` in `play.log`) | Not supported (see the GTX 10-Series entry in section 4). `LUCIAS_ALLOW_NO_RT=1` runs anyway, expect a crash in 3D scenes. Under Wine/Proton, check `VKD3D_CONFIG` for `nodxr`. |
| **`-2147483645`** | `0x80000003` | Engine breakpoint / assertion (`int3`) | Check the `+0x...` offset in `Lucias\data\7952987A\crashes.log` against **Section 3** below! (Usually missing `ttdb_graphics.ttpf` or custom `resolution` in `settings.ini`). |

---

## 2. Detailed Fixes for Common Errors

### A. Device removed (`0x887A0005`) or device hung (`0x887A0006`)
- **On NVIDIA GPUs:** Almost always caused by NVIDIA's default **512 MiB shader heap** filling up once ~2,200+ ray-tracing/compute pipelines are loaded right after the loading screen.
  - **Fix:** Open **PowerShell as Administrator** and run one command:
    ```powershell
    & "C:\path\to\Lucias\bin\lucias.exe" nv-profile --mb 2048
    ```
    *(Use `--mb 1024` on 8 GB cards.)* Verify it applied by running `& "C:\path\to\Lucias\bin\lucias.exe" nv-profile`.
  - Make sure **Resizable BAR** is enabled in BIOS and Windows **Hardware-Accelerated GPU Scheduling (HAGS)** is on.
- **NVIDIA, removal minutes into play with the shader heap already set:** the log line `no breadcrumbs (... 0x887A0004)` in older builds is *not* the reason (it only means device-removed data was off); the reason is the `0x887A0005` after it. To find which part of the layer goes with the removal, run one change at a time from a `cmd` window in the `Lucias` folder, each until it crashes or clearly outlasts the usual time:
  1. `set LUCIAS_D3D12_DRED=1` — no change in behaviour; the log then names the command and faulting address. Attach that `play.log` to the issue. If it says no list was in flight and no page fault, the device was removed outside lucias's command lists: check the shader heap above first.
  2. `set LUCIAS_BYTE_VIEWS=0` — buffer views by element instead of the 1.620 byte-offset views.
  3. `set LUCIAS_SHADER_REPLACE=0` — no replacement shaders (first start rebuilds the affected pipelines).
  Then `series-s.cmd`. The first switch that makes the removal go away names the suspect. The log also names Windows' TDR settings (`TdrLevel`, `TdrDelay`, `TdrDdiDelay`), and warns when a GPU hang would freeze the PC or blue-screen it instead of ending the run with a device removal.
- **On AMD GPUs (e.g., RX 6700 XT / 6900 XT / 7000 / 9000):**
  - Launch with **`series-s.cmd`** first (Series X mode allocates significantly larger heaps and ray-tracing pools).
  - Delete `Lucias\cache` after updating drivers or `lucias.exe`.
  - In `options.ini`, set `stream_budget = 2500` (for 8–12 GB cards) to prevent VRAM eviction hangs during world entry.
- **Which D3D12 runtime runs:** lucias.exe asks Windows for the Agility SDK runtime in `bin\D3D12\` (1.620). If that `D3D12Core.dll` is missing, or is another version, lucias uses Windows' own runtime or the file's version, and says so in the log (`D3D12 runtime: asking Windows for SDK version ...`). To bisect a device removal, `set LUCIAS_AGILITY=0` runs on Windows' own D3D12 runtime instead (it also turns byte-offset buffer views off).

### B. `exit -1073741819` (`0xC0000005`) on AMD RX 9060 XT / RX 9070 / RX 9070 XT
- **Cause:** AMD's `amdxc64.dll` shader compiler had two null-pointer crashes on RDNA 3/4 drivers:
  1. When a buffer's `getDimensions` size query shared a uniform heap handle with the buffer's loads.
  2. When compiling pixel shader `cad3ecfdcdcf2a7d` (breakable-glass alpha prepass).
- **Fix:**
  1. On the [Releases page](https://github.com/igvcc/lucias-main/releases), download the latest `v1.4.0` release. See [releases](releases.md).
  2. **Delete the entire `Lucias\cache` folder** (mandatory — otherwise previously cached DXIL before the translator fix will still be fed to `amdxc64.dll`!).
  3. Launch `series-s.cmd`.
  4. If a specific new shader hash still faults on an experimental AMD driver, you can skip it via `$env:LUCIAS_LEAVE_OUT = '<16-char-hex-hash>'`.

### C. `exit -1073740791` (`WaterTarget: no host copy of the texture; stopping`)
- Also check your Windows **commit limit**: this title allocates far beyond physical RAM. Press `Win+R`, run `SystemPropertiesPerformance.exe` → Advanced → Virtual memory: use **System managed size**, or a custom pagefile of at least **2× your physical RAM**, on an SSD with free space. A small/disabled pagefile on 16–32 GB machines is a known cause of this exit (and of multi-second freezes while Windows expands commit).
- **Cause:** `lucias` could not allocate the host D3D12 texture/readback copy for `WaterTarget` at startup.
- **Fix 1 (90% of cases — Laptops & Desktop CPUs with iGPUs like Ryzen 7000/9000 or Intel non-F):**
  - Windows routed `lucias.exe` to your integrated Radeon/Intel graphics instead of your dedicated GPU!
  - Go to **Windows Settings > System > Display > Graphics**, click **Add desktop app**, browse to `Lucias\bin\lucias.exe`, and set it to **High Performance**.
- **Fix 2 (Tight VRAM on 6–8 GB GPUs):**
  - Use **`series-s.cmd`** (not `series-x.cmd`).
  - Edit `Lucias\options.ini` and set `stream_budget = 2000` (or `2500`).
  - Close VRAM-heavy background apps (web browsers, Wallpaper Engine, hardware-accelerated overlays).

### D. `Error: no replacement shaders: none of these folders exists`
- **Cause:** You ran `lucias.exe` outside the Lucias runtime folder. (A source build run from `target\release\` finds `target\shader-replace` on its own; with a custom `CARGO_TARGET_DIR`, set `LUCIAS_SHADER_REPLACE` to the repository's `target\shader-replace`.)
- **Fix:** Run the bundled `Lucias-Universal.exe` / `Lucias-Zen3.exe`, or copy your custom `lucias.exe` beside `shader-replace\` and `dlss\` (or set `LUCIAS_SHADER_REPLACE`).

### E. Command Prompt Opens and Closes Immediately
- **Cause:** Either `configure.cmd` was never run (`no game-dir.txt`), `game-dir.txt` points to the wrong folder (no `game_scarlett_master.exe`), `options.ini` has an invalid value (`frame_rate` only accepts `30`, `40`, or `60`), or you double-clicked `lucias.exe` directly.
- **Fix:** Run `configure.cmd` first, check `Lucias\options.ini`, and run `series-s.cmd` from an open Command Prompt window to read any error message printed.
- **If the error says `options.ini: not an option: game_dir =`:** remove the `game_dir` line from `options.ini`. The launcher does not accept the game path as an `options.ini` setting; select the folder with `configure.cmd` (which writes `game-dir.txt`). When launching `lucias.exe` directly, the equivalent runtime setting is the `LUCIAS_GAME_DIR` environment variable.

---

## 3. Diagnosing `exit -2147483645` (`0x80000003`) by Exact Crash Offset

Whenever the game exits with **`-2147483645`**, open **`Lucias\data\7952987A\crashes.log`** in Notepad and look at `#0` at the end of the file:
```text
lucias: unhandled exception 0x80000003 at lucias-image-b99f876b74d4a77f.dll+0x3e42541
```
Match the **`+0x...`** offset after `dll` to the table below:

### `+0x3e42541` — Crashes a Few Seconds After the Title Screen
- **Registers:** `rcx = 0x1f31873945e`, `rsi = 0xf98c39ca2f0cd62a`, `rdi = 0x29db39a8e9fc1f17`
- **Exact Cause:** Your game folder is missing **`data\ttdb\graphics\ttdb_graphics.ttpf`** (exact size **`34,411,776` bytes**). Incomplete game dumps sometimes only have `ttdb_peds.ttpf`, `ttdb_props.ttpf`, and `textures_loose.ttpf` inside `data\ttdb\` with no `graphics\` subfolder. When the game looks up a graphics texture database key while entering the world, it hits this exact breakpoint.
- **Fix:** Check `<game_dir>\data\ttdb\graphics\ttdb_graphics.ttpf`. Restore/recheck that file from a complete game package, and verify `Lucias\game-dir.txt` points to the complete game directory.

### `+0x247af2d` — Crashes Immediately at Startup (`System Init, Frame 0`) After Changing Resolution
- **Exact Cause:** On older builds, changing `resolution` away from the console preset's native output size (`3840x2160` on `series-x.cmd`, `1920x1080` on `series-s.cmd`) asserted the UI render-target pool check at `+0x247af2d`. Current builds automatically patch the retail UI pool (`+0x247AD4A` / `+0x247AD45`) for supported presets (`2560x1440`, `1920x1080`, `1664x936`, `1280x720`, plus `3440x1440` and `5120x1440`), so this error now only triggers on older versions or unsupported custom dimensions.
- **Fix:**
  1. Update to a recent build that supports `2560x1440` / `1440p`, `1920x1080` / `1080p`, `1664x936` / `936p`, and `1280x720` / `720p` on Series X, or delete `resolution = ...` from `Lucias\data\7952987A\settings.ini` to reset to console default.
  2. You can also keep output resolution higher and lower **`Upscaler Scale`** in the `F10` menu (`Quality` / `Balanced` / `Performance`) to reduce internal rendering load.
  3. For **21:9 / 32:9 Ultrawide**, use `resolution = 3440x1440` or `5120x1440` (or [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide)).

### `+0x2219650` — Crashes During Boot Screens on Series S
- **Registers:** `rdx = rdi = 0x882000`, `r8 = rsi = 0x10000`
- **Exact Cause:** Series S mode does not support native `1920x1080` DLAA (`upscaler_mode = native`).
- **Fix:** Open `Lucias\data\7952987A\settings.ini` and change `upscaler_mode` to `quality` or `performance`, or use `series-x.cmd`.

### `+0x2237178` or `+0x2237320` — Crashes Within 1 Second (`System Init, Frame 0`)
- **Exact Cause:** Package mount failure — `appdata0.rpf` is missing, corrupted, renamed (e.g. `appdata0 (1).rpf`), or `game_scarlett_master.exe` is in a parent folder above the `.rpf` files.
- **Fix:** Keep `game_scarlett_master.exe` in the exact same directory as `appdata0.rpf` and the other `.rpf` archives, and re-run `configure.cmd`.

### `+0x1ce6e13` or `+0x29defb1` — Crashes During Boot or 1–4 Minutes Into Loading Screen
- **Exact Cause:** Truncated or zero-filled `.rpf` files (often `pack\story000_restofworld\story000_restofworld.rpf` or `levels.rpf` from an interrupted copy/extraction that still shows the expected file size).
- **Fix:** Re-verify file integrity and re-copy any corrupted `.rpf` files from your original backup.

### `+0x4dcbc9d` — Crashes About 15 Seconds After Launch (`Frame: 82`)
- **Registers:** `rax = 0x17fb0`, `rbx = 0x50`, `rsi = r8 = 0x6c0`
- **Exact Cause:** The game could not set up your default playback device (it uses Windows spatial audio, `ISpatialAudioClient`, on it) and went on without an audio output. In that mode its audio mix takes the audio stream lock and returns without giving it back (a bug in the game that a console never reaches). The audio thread then waits on that lock forever, nothing empties the effect command buffers the game fills every tick, and the game breaks when one is full.
- **Fix:** Fixed in lucias: the game's early return now goes through its own unlocking exit, so the game keeps running. It has no sound while it has no output, and the log says so (`audio: the title found no audio output it could use`); it may stay silent until the playback device changes or you restart the game. What may help: on the one PC where this was seen, the default playback device had never had its spatial sound set, and setting it once (**Settings → System → Sound → your device → Spatial sound → Windows Sonic for Headphones**, then back to **Off** if you like) made the game's setup succeed from then on. Which step of the setup failed there is not known.

### `+0x2215c35` or `+0x23cf683` — Freeze for 30 Seconds Followed by Crash
- **Exact Cause:** The title's 30-second hang watchdog fired because the main loop stalled (usually heavy first-time shader compilation or disk I/O stall).
- **To see what stalled:** `set LUCIAS_STACKS_AT_KILL=1` prints every thread's stack at the kill. **To ride out a stall:** `set LUCIAS_TITLE_WATCHDOG=0` tells the watchdog to quit (a real hang then no longer ends by itself).
- **Fix:** Simply relaunch — already-compiled pipeline blobs in `Lucias\cache` are kept, so the next start picks up right where it left off.

---

## 4. Visual, Audio & Input Quirks

- **Controller / Keyboard / Mouse Doesn't Respond at Title Screen:**
  - Wait for the pipeline compilation counter at the top of the screen to finish! Input is intentionally held until all queued pipelines finish compiling.
  - If a controller still doesn't respond afterward, close **Steam** (Steam Input hijacks controllers) and **DS4Windows** (not needed — DualSense & DS4 work natively in Enhanced `lucias.exe`).
- **Grey Screen After the Compilation Counter Reaches 100%:**
  - Expected and not a hang: the title is sitting on its idle screen (IIS), which renders as a plain grey screen until it receives a Start press. Press **Enter** (keyboard) or **Start**/**A** (controller) and the title menu appears. Input is *not* held at this point — the title is simply waiting, with the process mostly idle and no errors in `play.log`.
  - If the screen stays grey/black for minutes with audio playing but no picture ever appearing (no logos, no menu), that is a different fault — attach `zip-logs` (see How to Report a Bug Properly below) instead of deleting the cache.
- **1440p Monitor Shows a White Picture When Pressing `Alt+Enter` on `series-x.cmd`:**
  - Known quirk when stretching a `3840x2160` Series X swapchain via `Alt+Enter` on certain `2560x1440` displays (opening the pause menu temporarily restores it).
  - **Workaround:** Play in the normal window (Windows DWM scales it cleanly without white-out), use a third-party borderless window utility (e.g. Borderless Gaming), or run `series-s.cmd`.
- **Missing Voices / Audio During Phone Calls:**
  - **Fixed in [`v2026.12.05-enhanced-v5`](https://github.com/igvcc/lucias-main/releases/latest)+** — ported full `DECODE_CONVERT_OPUS` and `CONVERT_PCM` sample-rate conversion (`xapu.dll`) along with XMA2 overlap-buffer carry/resume (`acphal.dll` / `lucias-formats`). Replace `Lucias\bin\lucias.exe` with the latest release.
  - *(Note: if the caller icon or subtitles shimmer/flicker while FSR Frame Generation is enabled, try toggling **Frame Generation: Off** in `F10`.)*
- **Windows Defender Flagging `lucias.exe` / `lucias.zip`:**
  - False positive: `lucias.exe` is an unsigned Rust compatibility layer that maps and patches an Xbox PE executable in memory, which triggers generic heuristic detections. Full GPL-3.0 source is in this repository if you prefer to audit and run `cargo build --release -p lucias` yourself.
- **GTX 10-Series (Pascal, e.g., GTX 1080 Ti) / Older GPUs Without DXR or Mesh Shaders:**
  - The game heavily uses DirectX 12 Ultimate features (Shader Model 6.6, hardware ray tracing / DXR, tiled resources). Cards without DXR / SM 6.6 (GTX 10-series, GTX 16-series) are not supported by Lucias's GPU layer. If `logs/play.log` reports `host GPU has no mesh shaders (or no shader model 6.6)`, the host cannot create the affected translated mesh-shader pipeline; missing geometry or black areas can therefore be a hardware-capability limitation, not damaged game textures. Reinstalling the game or clearing its texture cache cannot add these D3D12 features.
  - On a card with no DXR at all (tier 0.0, e.g. GTX 1650) lucias stops when it makes its GPU device: `play.log` shows `host device: unsupported GPU`, and lucias exits with code 78. `LUCIAS_ALLOW_NO_RT=1` starts the title anyway, without host ray tracing; it is expected to stall or crash once 3D gameplay begins. A tier 1.0 card (e.g. GTX 1660) runs with a `host device: DXR tier 1.0` warning: host ray tracing stays off, so indirectly lit places are dark. Under Wine/Proton the tier comes from vkd3d-proton: make sure `VKD3D_CONFIG` has no `nodxr`.
- **Linux / Proton (`vkd3d-proton`):**
  - Use the **Linux/Proton release zip** and the `linux/` scripts inside it (see `README-LINUX.txt` in the zip) — do not use `configure.cmd`/`series-x.cmd` on Linux (Windows PowerShell wrappers). Scripts are pure LF.
  - Black world/models but UI fine on Linux = Wine's stub `d3dcompiler_47.dll`: run `linux/setup.sh` (installs Microsoft's real one) or `winetricks -q d3dcompiler_47`.
  - **NVIDIA GPUs with 12 GB VRAM running Series X:** if card memory is exhausted while entering the world, try `LUCIAS_WINE_NO_SPARSE=0` for one run (export it in the shell before starting `linux/run.sh`). This restores reserved/tiled buffers; one RTX 5070 12 GB A/B report measured about 0.2–0.6 GiB less whole-card use ([#897](https://github.com/igvcc/lucias-main/issues/897)). Treat this as a per-system workaround, not a new default: `LUCIAS_WINE_NO_SPARSE=1` remains the NVIDIA Wine default to avoid a known Proton/vkd3d-proton GPU-VA mapping failure (`intermapRegisterDmaMapping`). If that failure appears, switch back to `1`.
  - **AMD RDNA 2 / RADV warm-cache corruption (`#732`):** set `LUCIAS_PIPELINE_BLOBS=0` in `linux.env` (skips disk blob deserialization while keeping `created-pipelines.bin` and Mesa's cache).
  - **AMD RADV copy queue (opt-in, `#498`):** set `LUCIAS_RADV_TRANSFER_QUEUE=1` (or `RADV_EXPERIMENTAL=transfer_queue`) on Mesa RADV — reported ~2x frame-time improvement on RX 7900 XTX.
  - `Unable to read VR Path Registry ... openvrpaths.vrpath` (`#472`) is harmless on non-VR setups — do not install SteamVR; inspect earlier `play.log` lines for the actual error.
- **AMD Radeon `0x887A0006` / `0x887A0005` (`-2005270523`) at World Entry:**
  - Use the **`v1.1.8-amd` (or newer `-amd` pre-release)** build, which adds **`LUCIAS_NO_LIVE_QUADS`** (`#353`/`#430` live-quads kill-form fix) and raw null UAV views (`#761`/`#762`). If it still occurs, run once with `LUCIAS_D3D12_DRED=1` and attach `zip-logs`.
- **240Hz+ DSC Monitor Shows "No Signal" in Borderless Fullscreen:**
  - **Fixed in v1.1.8 (`#804`)** — update to `v1.1.8+`.
- **DualSense R2 Trigger Stuck Stiff / Pressed with `LUCIAS_DS_TRIGGERS=1`:**
  - **Fixed in v1.1.8 (`#875`)** — zero-strength mode `0x26` now emits `effect_off()` (`0x05`) and triggers release cleanly on exit.
- **`controls.ini` Seems Ignored / Wrong Keys:**
  - The log (`logs\play.log`) now tells you exactly: search `controls.ini` — either `loaded custom controls.ini path=... entries=N` or `no controls.ini found (default keybinds in use)` listing every path searched. Put `controls.ini` next to `options.ini` (the `Lucias\` folder root), or set `LUCIAS_CONTROLS_INI` to its full path. In-game, **F10 → Controls** (v1.1.3+) edits and saves it live.
- **Pipelines Compile Again on Every Launch (Same Version):**
  - Check the release's **Shader/pipeline cache** label first (NONE updates never recompile). If it still recompiles: (1) you are launching from a different folder than last time — `cache\` lives in the `Lucias\` folder, so don't alternate between two extracts; (2) something deletes `cache\` (antivirus cleanup, extracting updates over the folder with "delete extra files"); (3) you updated across a FULL-cache release. Copy `cache\` + `data\` + `game-dir.txt` when moving folders.
- **Pipelines That Were Compiled Before Hitch on First Use Again (Suspect Warm Manifest):**
  - The start skips pipelines whose compiled file is already on disk using `warm-manifest-v1.bin` in `cache\pipelines\blobs-...\` (or under `LUCIAS_PIPELINE_CACHE_DIR`). It is rebuilt by itself for a new lucias build, driver, D3D12 runtime, replacement shaders, translation setting, or any other `LUCIAS_`/`VKD3D_` setting except runtime-only ones (`LUCIAS_LOG`, `LUCIAS_PRELOAD*`, `LUCIAS_KEEP_*`, `LUCIAS_QUAD_PREWARM`, ...), and an entry whose file is missing is compiled as usual. If you still suspect it, close lucias and delete just `warm-manifest-v1.bin` (the next start translates every listed pipeline once and writes it again), or run once with `LUCIAS_WARM_MANIFEST=verify` and look for `pipeline warm manifest: an entry names another blob` in `play.log`. `LUCIAS_WARM_MANIFEST=0` turns it off. Do not delete the rest of `cache\` for this.
- **Stuck in First-Person View After an Update:**
  - It's a saved setting, not your save file: press **F7** to toggle it back, or set `first_person = off` in `data\7952987A\settings.ini` (F10 → Picture → *First-person view* also shows its state). An accidental F7 press is the usual cause.
- **Pixelated / Blocky Shadows (Worse Above 1080p):**
  - Try in order: in-game RT Local Shadows on **Low**, `series-s.cmd` (its shadow setup differs), and F10 *Texture detail* at full. If the blocks appear only while pipelines are still compiling at launch and clear after a minute, that's pipeline warm-up, not settings. Still blocky afterwards? Attach `zip-logs` — we need the first `refused`/`dropped` lines.
  - **NVIDIA sun-shadow workaround (e.g. RTX 3080 Ti, Series X & S):** if coarse square shadow blocks persist on sunlit surfaces, set `directional_screen_space_shadow_quality = 0`, `rt_directional_shadows = low`, and `shadow_soft_shadows = low` in `data\7952987A\settings.ini`.
- **Stutter Every 5 Seconds / Progressive Slowdown & Audio Crackle Over Time:**
  - **Update to v1.1.8+**, which removes the blocking 5-second GPU `settle()` hitch (`#464`), fixes the progressive host RAM leak (`#795`/`#826`), decouples XMA audio decoding from mixer stalls (`#515`), and adds `LUCIAS_AUDIO_LOCK=1` (`#860`).
  - For shader-compile hitches while driving, launch with `LUCIAS_PIPELINE_WAIT_MS=8`, keep your Windows pagefile on an SSD with room, and check pacing data in the `F9` panel.

---

## 5. How to Report a Bug Properly (`lucias zip-logs`)

If your issue isn't solved above, bundle your logs with the following steps. The tool masks common Windows and Linux profile paths in text. Review file names and contents for personal information before sharing.

1. Open **PowerShell** or **Command Prompt** and run:
   ```powershell
   & "C:\path\to\Lucias\bin\lucias.exe" zip-logs
   ```
2. Find the generated `lucias-logs-<timestamp>.zip` inside **`Lucias\logs\`**.
3. Open a new issue at **[github.com/igvcc/lucias-main/issues](https://github.com/igvcc/lucias-main/issues)** and attach:
   - The `lucias-logs-*.zip` file
   - Your **GPU model + VRAM**, **driver version**, **CPU**, and **RAM**
   - Whether you launched **`series-s.cmd`** or **`series-x.cmd`**
