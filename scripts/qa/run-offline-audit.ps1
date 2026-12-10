param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$GameDir,
    [string]$ShaderReplaceDir = "",
    [string]$OutDir = ""
)

$ErrorActionPreference = "Continue"
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot "local-data\qa\offline"
}
if (-not [string]::IsNullOrWhiteSpace($ShaderReplaceDir)) {
    $env:LUCIAS_SHADER_REPLACE = $ShaderReplaceDir
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Write-Host "=== LAYER 1: OFFLINE SHADER TRANSLATION + DXIL VALIDATION ==="
$trOut = Join-Path $OutDir "translate-validate.log"
& $Exe translate --validate --pipelines $GameDir 1> $trOut 2>&1
Write-Host "Translate exit=$LASTEXITCODE -> $trOut"
Get-Content $trOut -Tail 25

Write-Host "`n=== LAYER 2: PE IMPORT CENSUS ==="
$cenOut = Join-Path $OutDir "census.log"
& $Exe census --missing $GameDir 1> $cenOut 2>&1
Write-Host "Census exit=$LASTEXITCODE -> $cenOut"
Get-Content $cenOut -Tail 30
