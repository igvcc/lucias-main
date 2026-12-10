# Lucias — Complete User Guide (`v1.4.0`)

Welcome to **Lucias**, the unified single-file launcher and Xbox Series compatibility runtime for Windows 10/11.

---

## 1. Which Download Should I Pick?

Go to the **Releases** page and download **one** file:

| File | Best For |
|---|---|
| **`Lucias-Universal.exe`** | **Most users** — works on any modern Intel or AMD CPU (2015+, x86-64-v3 / AVX2). |
| **`Lucias-Zen3.exe`** | **AMD Ryzen 5000 / 7000 / 9000** users (compiled with `-C target-cpu=znver3` for maximum CPU throughput). |

Both files are **100% self-contained**: on first launch, the embedded DLSS-only runtime bundle unpacks automatically to `%LOCALAPPDATA%\Lucias\runtime\`.

---

## 2. First-Time Setup (30 Seconds)

1. Place `Lucias-Universal.exe` (or `Lucias-Zen3.exe`) into any folder you like (for example `C:\Games\Lucias\`).
2. Double-click the `.exe` — the native dark-mode launcher window opens with **no console window** and **no PowerShell**.
3. If the red **First-time setup** banner appears, click **📁 Select Game Folder** and choose the directory containing your legally owned copy of `game_scarlett_master.exe`.
4. Click **✨ Auto-Optimize for My PC**. Lucias reads your GPU, exact VRAM, CPU threads, and free RAM via Windows DXGI and applies stutter-free settings automatically.
5. *(Recommended for NVIDIA GPUs)* Open **🩺 Doctor** → click **⚡ Fix NVIDIA 2048 MB Heap** once to prevent `0x887A0005` GPU Device Lost crashes.
6. Under **Quick Settings → Controller Prompts**, pick **Auto** (live DualShock / Xbox / KBM auto-switching), **PlayStation**, **Xbox**, or **Keyboard**.
7. Click **▶ PLAY**.

---

## 3. Understanding the 1-Click Presets

- **Series S Smooth (`8 GB BEST`)**: 1080p Balanced DLSS (Preset E), DLSS Frame Generation 2×/3×, `TD=2`, `4000 MB` stream budget (`0` pager refusals), `78%` VRAM placement cap + 88% `LUCIAS_VRAM_GUARD` + `LUCIAS_HEAP_COALESCE_GAP=4096`. Designed for **multi-hour stutter-free sessions** (~28 base / ~56–86 FPS with DLSS FG 2×/3×) on 8 GB GPUs like the RTX 3070 / RTX 4060.
- **Series X Balanced (`HIGH 1080P`)**: Xbox Series X lighting, sharp 32-lane shadows & 3D volumetric clouds at 1080p Balanced with sharper `TD=1` textures and `4000 MB` stream budget (~28 base / ~56–85 FPS with DLSS FG 2×/3× on 8 GB GPUs, ~6.7 GB VRAM). Recommended for 8–12+ GB GPUs.
- **Series X Native 1080p (`100% DLAA`)**: Full native `1920×1080` rendering with zero downscaling (`4000 MB` stream budget on 8 GB cards, `default` on 16+ GB cards). Best on 12–16+ GB GPUs or paired with DLSS FG 2×/3×.
- **Turbo (`6 GB MAX FPS`)**: 720p upscaled, low shadows, `2400 MB` stream budget. Built for 6 GB VRAM cards and maximum framerate.

---

## 4. In-Game Controls & Live Overlays

| Key | Feature |
|---|---|
| **`F4`** | Open / close the built-in **Mod Menu** (120/120 items wired: Fire/Explosive Ammo, Explosive Melee, wardrobe/outfits, 3 persistent teleport slots, vehicles, weather, time) |
| **`F7`** | Toggle **First-Person view** on foot and driving |
| **`F9`** | Toggle the **Performance HUD** (FPS, frame time, p99, VRAM, CPU%) |
| **`F10`** | Open the **Live Settings Menu** — most upscaler, Frame Generation, and graphics changes apply immediately without restarting (`rt_local_shadows` applies on next start) |
| **`F12`** | Capture a native full-resolution **PNG screenshot** to `%LOCALAPPDATA%\Lucias\screenshots\` |

### Session Telemetry & Remote Play in the Launcher
- **Avg FPS**: Keep the launcher open while playing to view your live **Session Avg FPS** (automatically filters out loading screens), or click **■ STOP GAME** at any time.
- **Remote Play (iPhone / Web)**: Toggle **Remote Play** On in Quick Settings, choose `720p`/`1080p` and `30`/`60` FPS, and scan the live QR code on your phone or tablet to stream and play over LAN.

---

## 5. Adding Other / Custom Builds

Click the **`+ Add Custom Build`** card in the **Builds** shelf and select any `.exe` or `.cmd` build on your machine. Custom builds are saved to `%APPDATA%\LuciasLauncher\config.json` and can be removed anytime with the `✕` button.

---

## 6. Using the Built-In Doctor & 1-Click Maintenance

Click **🩺 Doctor** in the top bar to run automatic health checks:
1. **GPU & VRAM** detection
2. **Game Folder** (`game_scarlett_master.exe`) verification
3. **Unified Engine & Runtime Bundle** status
4. **DLSS & Streamline Frame Generation DLLs** check
5. **No Foreign `dxgi.dll` Conflict** (foreign `dxgi.dll` hooks block Streamline Frame Generation)
6. **Shader Pipeline Cache** status
7. **Available System RAM** check
8. **Dynamic VRAM Guard & F12 Screenshots** status

Built-in 1-click actions:
- **⚡ Fix NVIDIA 2048 MB Heap** — Raises NVIDIA's shader heap from 512 MiB to 2048 MiB (prevents `0x887A0005` Device Lost).
- **🧹 Clear Shader Cache** — Clears `cache/pipelines/` without touching any saves.
- **💾 Backup Saves** — Copies `data\7952987A\` to a timestamped backup under `%LOCALAPPDATA%\Lucias\save-backups\`.
- **🔧 1-Click Repair** — Cleans stale crash/error logs and terminates any hung game processes.
