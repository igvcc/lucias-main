param(
    [Parameter(Mandatory=$true)][string]$Label,
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$GameExe,
    [Parameter(Mandatory=$true)][string]$RuntimeDir,
    [string]$CacheDir = "",
    [string]$DataDir = "",
    [string]$InputScript = "",
    [int]$WorldSeconds = 40,
    [int]$MaxTotalSeconds = 240,
    [int]$StreamBudget = 4000,
    [string]$Console = "series-s",
    [switch]$D3D12Debug,
    [switch]$CaptureFlicker,
    [hashtable]$ExtraEnv = @{}
)

$ErrorActionPreference = "Continue"
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$outDir = Join-Path $repoRoot "local-data\qa\live\$Label"
$framesDir = Join-Path $outDir "frames"
New-Item -ItemType Directory -Force -Path $outDir, $framesDir | Out-Null
$logOut = Join-Path $outDir "stdout.log"
$logErr = Join-Path $outDir "stderr.log"
Remove-Item $logOut, $logErr -Force -ErrorAction SilentlyContinue
Remove-Item (Join-Path $framesDir "*.png") -Force -ErrorAction SilentlyContinue

# Stop any stale game process from prior QA runs
Get-Process | Where-Object { $_.ProcessName -match '^Lucias|^lucias|^game_scarlett' } | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1

Get-ChildItem Env:LUCIAS_* -ErrorAction SilentlyContinue | Remove-Item -ErrorAction SilentlyContinue
if (-not [string]::IsNullOrWhiteSpace($CacheDir)) { $env:LUCIAS_CACHE_DIR = $CacheDir }
if (-not [string]::IsNullOrWhiteSpace($DataDir))  { $env:LUCIAS_DATA_DIR = $DataDir }
$env:LUCIAS_SHADER_REPLACE = Join-Path $RuntimeDir "shader-replace"
$env:LUCIAS_DLSS_PATH = Join-Path $RuntimeDir "dlss"
$env:LUCIAS_STREAMLINE_DIR = Join-Path $RuntimeDir "streamline"
$env:LUCIAS_NO_ADVISOR = "1"
$env:LUCIAS_MFG_UNLOCKER = "1"
$env:LUCIAS_MFG_UNLOCKER_DLL = Join-Path $RuntimeDir "mfg\MFGUnlocker.dll"
$env:LUCIAS_SDL_PATH = $RuntimeDir
$env:LUCIAS_FRAME_RATE = "60"
$env:LUCIAS_FRAME_GENERATOR = "dlss"
$env:LUCIAS_FRAME_GENERATION = "2x"
$env:LUCIAS_DISPLAY_MODE = "borderless"
$env:LUCIAS_NATIVE_F16 = "0"
$env:LUCIAS_PREWARM_NO_HOLD = "1"
$env:LUCIAS_HOT_PREWARM = "1"
$env:LUCIAS_PRELOAD_THREADS = "8"
$env:LUCIAS_TEXTURE_AT_CACHE = "1"
$env:LUCIAS_COPY_MEMO = "1"
$env:LUCIAS_HEAP_COALESCE_GAP = "4096"
$env:LUCIAS_TEXTURE_DETAIL = "2"
$env:LUCIAS_KEPT_MIPS_MB = "64"
$env:LUCIAS_PIPELINE_WAIT_MS = "8"
$env:LUCIAS_KEEP_WORLD_LOAD = "1"
$env:LUCIAS_XMA_PRIORITY = "2"
$env:LUCIAS_VRAM_GUARD = "1"
$env:LUCIAS_PLACE_PCT = "78"
$env:LUCIAS_TIMER_US = "500"
$env:LUCIAS_DLSS_PRESET = "E"
$env:LUCIAS_TRAINER = "1"
$env:LUCIAS_GAME_ACTIONS = "1"
if (-not [string]::IsNullOrWhiteSpace($InputScript)) { $env:LUCIAS_INPUT_SCRIPT = $InputScript }

if ($D3D12Debug) {
    $env:LUCIAS_D3D12_DEBUG = "1"
    $env:LUCIAS_D3D12_DRED = "1"
}
if ($CaptureFlicker) {
    $env:LUCIAS_CAPTURE = $framesDir
    $env:LUCIAS_CAPTURE_WORLD = "1"
    $env:LUCIAS_CAPTURE_WORLD_EVERY = "1"
}
foreach ($k in $ExtraEnv.Keys) {
    Set-Item -Path "Env:$k" -Value $ExtraEnv[$k]
}

$workDir = Split-Path -Parent $Exe
Write-Host "[$(Get-Date -Format 'HH:mm:ss')] Launching QA run '$Label' (D3D12Debug=$D3D12Debug, CaptureFlicker=$CaptureFlicker)..."
$p = Start-Process -FilePath $Exe `
    -ArgumentList @("run", "`"$GameExe`"", "--execute", "--console", $Console, "--stream-budget", "$StreamBudget", "--", "-skipToIIS") `
    -WorkingDirectory $workDir `
    -RedirectStandardOutput $logOut `
    -RedirectStandardError $logErr `
    -PassThru

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$worldStart = $null
while ($sw.Elapsed.TotalSeconds -lt $MaxTotalSeconds) {
    if ($p.HasExited) {
        Write-Host "Process exited early at $([math]::Round($sw.Elapsed.TotalSeconds,1))s code=$($p.ExitCode)"
        break
    }
    if ($null -eq $worldStart -and (Test-Path $logErr)) {
        $tail = Get-Content $logErr -Tail 8 -ErrorAction SilentlyContinue
        foreach ($line in $tail) {
            if ($line -match '(\d+)\s+draws/frame' -and [int]$Matches[1] -gt 200) {
                $worldStart = $sw.Elapsed.TotalSeconds
                Write-Host "[$(Get-Date -Format 'HH:mm:ss')] Entered open world at $([math]::Round($worldStart,1))s ($($Matches[1]) draws/frame)"
                break
            }
        }
    }
    if ($null -ne $worldStart -and ($sw.Elapsed.TotalSeconds - $worldStart) -ge $WorldSeconds) {
        Write-Host "[$(Get-Date -Format 'HH:mm:ss')] Completed ${WorldSeconds}s in-world QA window."
        break
    }
    Start-Sleep -Seconds 3
}

if (-not $p.HasExited) {
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 1

$reportPath = Join-Path $outDir "report.md"
$heatmapPath = Join-Path $outDir "flicker_heatmap.png"
$analyzer = Join-Path $PSScriptRoot "qa_analyze.py"
python $analyzer --log $logErr --frames $framesDir --heatmap $heatmapPath --out $reportPath
