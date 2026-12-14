# Télécharge et extrait automatiquement `libmpv-2.dll` (Windows x86_64) à la racine de Mirukana.
$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
$DestDll = Join-Path $ProjectRoot "libmpv-2.dll"

if (Test-Path $DestDll) {
    Write-Host "[Mirukana] libmpv-2.dll est déjà présent : $DestDll" -ForegroundColor Green
    exit 0
}

Write-Host "[Mirukana] Recherche de la dernière release Windows x86_64 de libmpv..." -ForegroundColor Cyan

$Repos = @(
    "zhongfly/mpv-winbuild",
    "shinchiro/mpv-winbuild-cmake"
)

$AssetUrl = $null
$AssetName = $null

foreach ($Repo in $Repos) {
    try {
        $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "Mirukana-Setup" }
        $Match = $Release.assets | Where-Object {
            $_.name -match "^mpv-dev-x86_64-\d" -and $_.name -notmatch "v3" -and ($_.name -match "\.7z$" -or $_.name -match "\.zip$")
        } | Select-Object -First 1

        if (-not $Match) {
            $Match = $Release.assets | Where-Object {
                $_.name -match "mpv-dev-x86_64" -and ($_.name -match "\.7z$" -or $_.name -match "\.zip$")
            } | Select-Object -First 1
        }

        if ($Match) {
            $AssetUrl = $Match.browser_download_url
            $AssetName = $Match.name
            break
        }
    } catch {
        continue
    }
}

if (-not $AssetUrl) {
    throw "Impossible de trouver automatiquement l'archive mpv-dev-x86_64 sur GitHub."
}

$TempDir = Join-Path $env:TEMP "mirukana-mpv-setup"
if (Test-Path $TempDir) { Remove-Item -Recurse -Force $TempDir }
New-Item -ItemType Directory -Path $TempDir | Out-Null

$ArchivePath = Join-Path $TempDir $AssetName
Write-Host "[Mirukana] Téléchargement de $AssetName..." -ForegroundColor Cyan
Invoke-WebRequest -Uri $AssetUrl -OutFile $ArchivePath

Write-Host "[Mirukana] Extraction de libmpv-2.dll..." -ForegroundColor Cyan
& tar.exe -xf $ArchivePath -C $TempDir

$ExtractedDll = Get-ChildItem -Path $TempDir -Recurse -Filter "libmpv-2.dll" | Select-Object -First 1
if (-not $ExtractedDll) {
    throw "libmpv-2.dll introuvable dans l'archive extraite."
}

Copy-Item -Path $ExtractedDll.FullName -Destination $DestDll -Force

$DebugDir = Join-Path $ProjectRoot "target\debug"
if (Test-Path $DebugDir) {
    Copy-Item -Path $ExtractedDll.FullName -Destination (Join-Path $DebugDir "libmpv-2.dll") -Force
}

Remove-Item -Recurse -Force $TempDir
Write-Host "[Mirukana] Succès ! libmpv-2.dll installé dans $DestDll" -ForegroundColor Green
