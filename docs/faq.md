# Lucias — Frequently Asked Questions (FAQ)

---

### Q: Why does the game suddenly drop to 3–15 FPS after raising settings live or playing for 1–2+ hours on an 8 GB GPU?
**A:** On 8 GB VRAM cards (e.g. RTX 3070 / RTX 4060), exceeding the dedicated VRAM budget causes Windows WDDM to spill textures over PCIe into system RAM.
- **Immediate fix without restarting (keep your save!)**: Press **`F10`** in-game → switch **Upscaler Mode** to `Performance` (or toggle `Frame Generation` Off → On after 2 seconds). This rebuilds render targets and immediately frees VRAM so you can safely reach a save point.
- **Permanent fix**: Use the **Series S Smooth** or **Series X Balanced** preset (both use `stream_budget=4000`, `LUCIAS_VRAM_GUARD=1` at 88%, and `LUCIAS_HEAP_COALESCE_GAP=4096`).

---

### Q: The HUD / UI animates smoothly, but the game world briefly freezes while driving!
**A:** That happens when `stream_budget` is set too low (e.g. `2800`–`3200 MB`), starving the world streaming pager and causing millions of pager refusals.
- **Fix:** Set **Stream Budget** in Quick Settings to **`4000`** (for 8 GB cards) or **`Default`** (for 12–16+ GB cards). In `v1.4.0`, all 8 GB presets default to `4000 MB`.

---

### Q: I'm using a PS4 DualShock 4 or PS5 DualSense controller, but the game shows PC keyboard prompts!
**A:** Set **Controller Prompts** to **`Auto`** (switches live between DualShock, Xbox, and Keyboard/Mouse as you press inputs) or lock it to **`PlayStation`** in Quick Settings.

---

### Q: Which Frame Generation setting should I use on a 60 Hz monitor?
**A:** Use **`2x`** (not `3x`). On a 60 Hz display, `28–30 base FPS × 2 = 56–60 FPS` matches your monitor's refresh rate smoothly. Using `3x` pushes generated output above 60 Hz (`80–90 FPS`), which can cause frame pacing judder and extra input latency.

---

### Q: Why is `DLSS Preset E` recommended over `Preset M`?
**A:** Real GPU profiler measurements on RTX 3070 show **Preset E** takes only **`0.46 ms`** per frame versus **`~2.5 ms`** for Preset M (Transformer) — a **5× speedup** on DLSS upscaling with sharp 1080p image quality.

---

### Q: Frame Generation stopped working after I added ReShade / OptiScaler!
**A:** Any foreign `dxgi.dll` placed next to the executable intercepts `IDXGISwapChain` before Streamline and disables DLSS Frame Generation. Open **🩺 Doctor** in the launcher to verify **No Foreign `dxgi.dll` Conflict** is green.

---

### Q: Why did I get `0x887A0005` (GPU Device Lost)?
**A:** NVIDIA's default 512 MiB shader heap is too small for heavy open-world shader workloads. Open **🩺 Doctor** → click **⚡ Fix NVIDIA 2048 MB Heap** (or run `lucias.exe nv-profile --mb 2048` in an elevated PowerShell). You can also increase Windows' GPU timeout via `lucias.exe tdr --delay 10` and reboot.

---

### Q: What is exit code `-1073741515` (`0xC0000135`)?
**A:** A required Windows/runtime DLL (such as `SDL3.dll` or Visual C++ 2022 Redistributable) could not be found. Install the latest **Microsoft Visual C++ 2015–2022 Redistributable (x64)** and make sure you run the bundled `Lucias-Universal.exe` / `Lucias-Zen3.exe` (or keep `SDL3.dll` next to your custom-built binary).

---

### Q: Does Lucias require PowerShell or an internet connection?
**A:** **No.** Everything runs natively in Rust with Windows' built-in Edge WebView2 over an in-memory `app://` protocol. Zero PowerShell scripts and 100% offline (Remote Play only binds to your local LAN when you explicitly turn it On).

---

### Q: Windows Defender / Antivirus flagged the single `.exe` — is it safe?
**A:** Unsigned Rust executables that embed compressed archives or spawn child processes can occasionally trigger heuristic false positives. This repository is **100% open source** — you can inspect every line of code and compile your own binary from source using `cargo build --release -p lucias`.

---

### Q: Where are my saves, settings, screenshots, and launcher config stored?
- **Game saves & `settings.ini`**: `<folder_next_to_exe>\data\7952987A\`
- **Save backups**: `%LOCALAPPDATA%\Lucias\save-backups\`
- **Native `F12` screenshots**: `%LOCALAPPDATA%\Lucias\screenshots\` (override with `LUCIAS_SCREENSHOT_DIR`)
- **Shader pipeline cache**: `<folder_next_to_exe>\cache\`
- **Launcher settings & custom builds**: `%APPDATA%\LuciasLauncher\config.json`
- **Auto-extracted runtime files** *(when running standalone)*: `%LOCALAPPDATA%\Lucias\runtime\`
