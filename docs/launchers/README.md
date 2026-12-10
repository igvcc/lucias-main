# Windows Launcher Templates (KB+M, Xbox, PlayStation)

Ready-to-use, pure-ASCII `.bat` launchers for the root of a LuciasVI `Lucias\` runtime folder (next to `bin\`, `controls.ini`, `cache\`, and `data\`).

Each launcher pairs the right input mode (`LUCIAS_CONTROLS`) with matching on-screen button prompts (`LUCIAS_PROMPTS`) and writes timestamped logs under `logs\`. The console window of each play launcher is titled `LuciasVI - Series S/X (...)`; folder, file and `LUCIAS_*` variable names are unchanged.

## Quick Usage

Copy the `.bat` files from this folder into the root of your `Lucias\` folder, then:

1. **`1-Select-Game-Folder.bat`** — opens a folder picker for the directory containing `game_scarlett_master.exe` and writes `game-dir.txt`.
   - *Creating `game-dir.txt` by hand:* put the full path of the game folder on the first line and save the file as UTF-8 without a BOM (Notepad: **UTF-8**, not *UTF-8 with BOM* or *ANSI*), the same way the folder picker writes it. With another encoding, letters outside English (e.g. Cyrillic) can be misread, and older copies of these launchers reject any path saved with a BOM.
2. **`2-Fix-NVIDIA-ShaderHeap-RunAsAdmin.bat`** *(NVIDIA GPUs only, run once as Administrator)* — sets the NVIDIA driver shader heap (`2048 MiB` for 12 GB+ VRAM or `1024 MiB` for 8–10 GB VRAM) via `lucias.exe nv-profile`.
   - *Optional:* **`2b-Optional-Defender-Exclusion-RunAsAdmin.bat`** *(run as Administrator)* - excludes only `cache\pipelines` from Windows Defender real-time scanning, or removes that exclusion again. The first start writes about 75,000 small files there; Defender used about 4.5% of all processor time during a measured first compilation, so the gain is a few percent at most.
3. **Launch normally (NOT as Administrator)** using the file that matches your console profile and controller:

| Launcher | Profile | Input Mode | On-Screen Prompts | Notes |
|---|---|---|---|---|
| `3-Play-SeriesS-KBM.bat` / `3-Play-SeriesX-KBM.bat` | Series S / X | `LUCIAS_CONTROLS=mnk` | PC key caps (`LUCIAS_PROMPTS=keys`) | Direct 1:1 mouse (`LUCIAS_MOUSE_CAMERA=direct`), `LUCIAS_KEYBOARD_DRIVING=1`, `LUCIAS_VEHICLE_AUTO_CENTER=0`, uses `controls.ini` |
| `4-Play-SeriesS-Gamepad-Xbox.bat` / `4-Play-SeriesX-Gamepad-Xbox.bat` | Series S / X | `LUCIAS_CONTROLS=pad` | Xbox (`A/B/X/Y`, `LUCIAS_PROMPTS=xbox`) | Pure gamepad mode, mouse cursor stays free |
| `5-Play-SeriesS-Gamepad-PS.bat` / `5-Play-SeriesX-Gamepad-PS.bat` | Series S / X | `LUCIAS_CONTROLS=pad` | PlayStation (`LUCIAS_PROMPTS=playstation`) | Native DualSense / DualShock 4 over USB & Bluetooth (no DS4Windows needed) + `LUCIAS_DS_TRIGGERS=1` adaptive triggers |

## Optional: External MFG Unlocker (RTX 20/30)

RTX 40 (Ada) and RTX 50 (Blackwell) GPUs use `lucias`'s built-in MFG unlocker (`LUCIAS_MFG_UNLOCKER=1` or `F10` -> **MFG Unlocker**) without any external DLL.

If you use a third-party `MFGUnlocker.dll` or `winmm.dll` (for example on RTX 20/30 alongside NVIDIA Streamline DLLs in `bin\streamline\`):

1. **Auto-discovery (recommended):** Place `MFGUnlocker.dll` or `winmm.dll` in `Lucias\mfg\`, `Lucias\bin\mfg\`, or `%LOCALAPPDATA%\lucias\mfg-unlocker\`, and enable `LUCIAS_MFG_UNLOCKER=1` (or `F10` -> **MFG Unlocker**).
2. **Custom folder via `LUCIAS_MFG_UNLOCKER_DLL`:** If you place the DLL at `Lucias\bin\mfg-unlocker\MFGUnlocker.dll`, use a launcher-relative path rather than a hardcoded drive letter:
   - In `bin\launch.ps1`:
     ```powershell
     $env:LUCIAS_MFG_UNLOCKER = '1'
     $env:LUCIAS_MFG_UNLOCKER_DLL = Join-Path $bin 'mfg-unlocker\MFGUnlocker.dll'
     ```
   - In any `.bat` launcher from this folder (before `pushd "%LUCIAS_ROOT%"`):
     ```bat
     set "LUCIAS_MFG_UNLOCKER=1"
     set "LUCIAS_MFG_UNLOCKER_DLL=%LUCIAS_ROOT%\bin\mfg-unlocker\MFGUnlocker.dll"
     ```

> [!NOTE]
> On RTX 20/30, an external unlocker's NGX detours can break DLSS SuperSampling (`0xBAD00004`, `#818`/`#1080`) while Streamline Frame Generation continues to work; see [docs/environment-variables.md](../environment-variables.md) for details.