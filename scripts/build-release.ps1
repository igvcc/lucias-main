# Builds unified single-file Lucia's executables (Launcher + Emulator):
#   1. Lucias-Universal.exe  (-C target-cpu=x86-64-v3, AVX2 — works on all modern Intel & AMD CPUs)
#   2. Lucias-Zen3.exe       (-C target-cpu=znver3 — tuned for AMD Ryzen 5000+ CPUs)
#
# Optional: pass -BundleDir <path> containing dlss/, fsr/, streamline/, mfg/, D3D12/,
# and shader-replace/ to embed a compressed self-extracting runtime bundle inside the exe.
# Third-party DLLs are never committed to the repository.
param(
    [string]$BundleDir = '',
    [string]$OutDir = '',
    [switch]$SkipUniversal,
    [switch]$SkipZen3
)
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot 'dist'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$running = Get-Process -Name 'lucias', 'game_scarlett_master', 'Lucias-Zen3', 'Lucias-Universal' -ErrorAction SilentlyContinue
if ($running) {
    Write-Warning "Detected running game/launcher processes ($($running.Name -join ', ')). Close them before overwriting deployed binaries."
}

Push-Location $repoRoot
try {
    if (-not [string]::IsNullOrWhiteSpace($BundleDir)) {
        if (-not (Test-Path $BundleDir)) {
            throw "BundleDir not found: $BundleDir"
        }
        $env:LUCIAS_BUNDLE_DIR = (Resolve-Path $BundleDir).Path
        Write-Host "Self-extracting bundle enabled from: $env:LUCIAS_BUNDLE_DIR"
    } else {
        Remove-Item Env:LUCIAS_BUNDLE_DIR -ErrorAction SilentlyContinue
        Write-Host "Building without embedded third-party DLL bundle (pass -BundleDir to embed)."
    }

    $env:LUCIAS_BUILD = "LuciasVI"

    if (-not $SkipUniversal) {
        Write-Host "=== [1/2] Building Lucias-Universal.exe (x86-64-v3 AVX2) ==="
        $env:RUSTFLAGS = '-C target-cpu=x86-64-v3'
        cargo build --release -p lucias --target-dir target-universal
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $uSrc = Join-Path $repoRoot 'target-universal\release\lucias.exe'
        $uDst = Join-Path $OutDir 'Lucias-Universal.exe'
        Copy-Item -LiteralPath $uSrc -Destination $uDst -Force
        $ui = Get-Item -LiteralPath $uDst
        Write-Host "Built: $($ui.FullName) ($([math]::Round($ui.Length / 1MB, 2)) MB)"
    }

    if (-not $SkipZen3) {
        Write-Host "=== [2/2] Building Lucias-Zen3.exe (znver3) ==="
        $env:RUSTFLAGS = '-C target-cpu=znver3'
        cargo build --release -p lucias
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $zSrc = Join-Path $repoRoot 'target\release\lucias.exe'
        $zDst = Join-Path $OutDir 'Lucias-Zen3.exe'
        Copy-Item -LiteralPath $zSrc -Destination $zDst -Force
        $zi = Get-Item -LiteralPath $zDst
        Write-Host "Built: $($zi.FullName) ($([math]::Round($zi.Length / 1MB, 2)) MB)"
    }
} finally {
    Pop-Location
}
