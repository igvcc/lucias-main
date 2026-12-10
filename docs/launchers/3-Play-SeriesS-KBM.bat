@echo off
setlocal
title LuciasVI - Series S (Keyboard + Mouse)
set "LUCIAS_ROOT=%~dp0"
if "%LUCIAS_ROOT:~-1%"=="\" set "LUCIAS_ROOT=%LUCIAS_ROOT:~0,-1%"

if not exist "%LUCIAS_ROOT%\game-dir.txt" (
    echo ERROR: game-dir.txt not found!
    echo Please run 1-Select-Game-Folder.bat first to choose your game folder.
    pause
    exit /b 1
)

rem game-dir.txt is UTF-8 (written by 1-Select-Game-Folder.bat): read it with code page 65001, then restore.
set "LUCIAS_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "LUCIAS_OLD_CP=%%c"
chcp 65001 >nul
set /p "LUCIAS_GAME_DIR="<"%LUCIAS_ROOT%\game-dir.txt"
if defined LUCIAS_OLD_CP chcp %LUCIAS_OLD_CP% >nul
set "LUCIAS_GAME_DIR=%LUCIAS_GAME_DIR:"=%"
if "%LUCIAS_GAME_DIR:~-1%"=="\" set "LUCIAS_GAME_DIR=%LUCIAS_GAME_DIR:~0,-1%"
set "LUCIAS_GAME_EXE=%LUCIAS_GAME_DIR%\game_scarlett_master.exe"

if not exist "%LUCIAS_GAME_EXE%" (
    echo ERROR: game_scarlett_master.exe not found at:
    echo   %LUCIAS_GAME_EXE%
    echo Please re-run 1-Select-Game-Folder.bat and pick the correct folder.
    pause
    exit /b 1
)

if not exist "%LUCIAS_ROOT%\cache" mkdir "%LUCIAS_ROOT%\cache"
if not exist "%LUCIAS_ROOT%\data" mkdir "%LUCIAS_ROOT%\data"
if not exist "%LUCIAS_ROOT%\logs" mkdir "%LUCIAS_ROOT%\logs"
if not exist "%LUCIAS_ROOT%\mods" mkdir "%LUCIAS_ROOT%\mods"

set "LUCIAS_CACHE_DIR=%LUCIAS_ROOT%\cache"
set "LUCIAS_DATA_DIR=%LUCIAS_ROOT%\data"
set "LUCIAS_DLSS_PATH=%LUCIAS_ROOT%\bin\dlss"
set "LUCIAS_FSR_PATH=%LUCIAS_ROOT%\bin\fsr"
set "LUCIAS_SHADER_REPLACE=%LUCIAS_ROOT%\bin\shader-replace"
set "LUCIAS_CONTROLS=mnk"
set "LUCIAS_CONTROLS_INI=%LUCIAS_ROOT%\controls.ini"
set "LUCIAS_PROMPTS=keys"
set "LUCIAS_MOUSE_CAMERA=direct"
set "LUCIAS_KEYBOARD_DRIVING=1"
set "LUCIAS_VEHICLE_AUTO_CENTER=0"
set "LUCIAS_DISPLAY_MODE=borderless"
set "LUCIAS_PRELOAD_THREADS=high"

echo Starting Lucias (Series S, Keyboard + Mouse)...
echo Game:     %LUCIAS_GAME_DIR%
echo Mode:     Keyboard + Mouse (PC key prompts, direct 1:1 mouse, keyboard driving)
echo Data:     %LUCIAS_DATA_DIR%
echo Cache:    %LUCIAS_CACHE_DIR%
echo In-game:  F10 = Settings, F9 = Overlay, F7 = 1st-Person, Alt+Enter = Fullscreen
echo.

pushd "%LUCIAS_ROOT%"
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$log = Join-Path (Join-Path $env:LUCIAS_ROOT 'logs') ('lucias-seriess-kbm-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date)); Write-Host ('Log: ' + $log); & (Join-Path $env:LUCIAS_ROOT 'bin\lucias.exe') run $env:LUCIAS_GAME_EXE --console series-s --execute 2>&1 | Tee-Object -LiteralPath $log; exit $LASTEXITCODE"
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" pause
exit /b %RC%