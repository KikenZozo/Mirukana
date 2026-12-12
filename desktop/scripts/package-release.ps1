# Builds, signs, and packages the official portable Mirukana v4.2.1 release (Windows x64)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$Version = "4.2.1"
$ProjectRoot = Split-Path -Parent $PSScriptRoot
Set-Location $ProjectRoot

Write-Host "[Mirukana] Compiling Release binary (v$Version)..." -ForegroundColor Cyan
cargo build --release -p mirukana
if ($LASTEXITCODE -ne 0) { throw "cargo build --release -p mirukana failed" }

$DistRoot = Join-Path $ProjectRoot "dist"
$ReleaseName = "Mirukana-v$Version-win-x64"
$AppDir = Join-Path $DistRoot $ReleaseName
$ZipOut = Join-Path $DistRoot "$ReleaseName.zip"
$CertOut = Join-Path $DistRoot "Mirukana-CodeSigning.cer"
$SumsOut = Join-Path $DistRoot "SHA256SUMS.txt"

if (Test-Path $AppDir) { Remove-Item -Recurse -Force $AppDir }
if (Test-Path $ZipOut) { Remove-Item -Force $ZipOut }
New-Item -ItemType Directory -Force -Path $AppDir | Out-Null

$ExeOut = Join-Path $AppDir "Mirukana.exe"
Copy-Item (Join-Path $ProjectRoot "target\release\mirukana.exe") $ExeOut -Force

Write-Host "[Mirukana] Signing Mirukana.exe with Authenticode certificate..." -ForegroundColor Cyan
& (Join-Path $PSScriptRoot "sign-release.ps1") -ExePath $ExeOut -OutCertPath $CertOut
if ($LASTEXITCODE -ne 0) { throw "sign-release.ps1 failed" }
Copy-Item $CertOut (Join-Path $AppDir "Mirukana-CodeSigning.cer") -Force

$Dll = Join-Path $ProjectRoot "libmpv-2.dll"
if (-not (Test-Path $Dll)) {
    throw "libmpv-2.dll not found. Run scripts/setup-libmpv.ps1 first."
}
Copy-Item $Dll (Join-Path $AppDir "libmpv-2.dll") -Force

$VocabDb = Join-Path $ProjectRoot "mirukana_vocab.sqlite3"
if (Test-Path $VocabDb) {
    $DistDb = Join-Path $AppDir "mirukana_vocab.sqlite3"
    Copy-Item $VocabDb $DistDb -Force
    if (Get-Command python -ErrorAction SilentlyContinue) {
        python -c "import sqlite3, sys; c=sqlite3.connect(sys.argv[1]); c.execute('DELETE FROM user_vocab'); c.commit(); c.execute('VACUUM'); c.close()" $DistDb
    }
}

$LicenseFile = Join-Path $ProjectRoot "LICENSE"
if (Test-Path $LicenseFile) {
    Copy-Item $LicenseFile (Join-Path $AppDir "LICENSE") -Force
}

$ReadmeTxt = @"
Mirukana 見る仮名 v$Version — Japanese Immersion Anime Player (Portable Windows x64)
================================================================================

Quick Start:
1. Launch Mirukana.exe.
2. Open "Discover", pick an anime and an episode: it streams over BitTorrent and Japanese subtitles are found automatically.
3. Choose your dictionary language anytime in the top bar or inside any word popup:
   English (EN), French (FR), Spanish (ES), German (DE), or Russian (RU).
4. If your video lacks Japanese subtitles:
   - Click "Generate JP" to transcribe Japanese audio offline (standalone Whisper, no Python needed), OR
   - Click "Online Subs" to download Japanese subtitles from Kitsunekko / Jimaku, OR
   - Drag and drop any .srt / .ass / .vtt file onto the window.
   - Use "Auto-Sync" (alass) to align mismatched subtitles directly to the audio track.
5. 1-Click Anki Mining:
   - Open Anki with the AnkiConnect add-on (Tools -> Add-ons -> Get Add-ons -> code 2055492159).
   - Hover any word and click "+ Anki" to automatically create a card with scene screenshot,
     exact dialogue audio clip, highlighted context sentence, Pitch Accent, and definitions.

Keyboard Shortcuts:
- F11 / Alt+Enter / Double-click : Pure zero-chrome Fullscreen (hover bottom edge for dock)
- Z                            : Toggle zoom-to-fill (panscan)
- Mouse wheel on video         : Adjust volume
- Space / Click video          : Play / Pause
- A / S / D (or Left / Right)  : Previous line / Replay line / Next line
- P                            : Toggle Auto-Pause at the end of each subtitle line
- F                            : Toggle Furigana above Kanji

Code Signing & Integrity Verification:
- Mirukana.exe is Authenticode-signed (SHA-256). The public certificate is included
  as Mirukana-CodeSigning.cer and SHA-256 hashes are published in SHA256SUMS.txt.
"@
Set-Content -Path (Join-Path $AppDir "README.txt") -Value $ReadmeTxt -Encoding UTF8

Write-Host "[Mirukana] Creating portable archive $ZipOut..." -ForegroundColor Cyan
Compress-Archive -Path $AppDir -DestinationPath $ZipOut -Force

$ZipHash = (Get-FileHash -Algorithm SHA256 -Path $ZipOut).Hash.ToLowerInvariant()
$ExeHash = (Get-FileHash -Algorithm SHA256 -Path $ExeOut).Hash.ToLowerInvariant()
$CertHash = (Get-FileHash -Algorithm SHA256 -Path $CertOut).Hash.ToLowerInvariant()

$SumsContent = @(
    "$ZipHash  $ReleaseName.zip"
    "$ExeHash  $ReleaseName/Mirukana.exe"
    "$CertHash  Mirukana-CodeSigning.cer"
)
Set-Content -Path $SumsOut -Value $SumsContent -Encoding UTF8

Write-Host "[Mirukana] Official release artifacts ready:" -ForegroundColor Green
Write-Host "  Archive  : $ZipOut ($ZipHash)"
Write-Host "  Exe      : $ExeOut ($ExeHash)"
Write-Host "  Cert     : $CertOut"
Write-Host "  Sums     : $SumsOut"
