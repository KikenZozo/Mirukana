# Downloads the LGPL build of libmpv for Windows (x86_64) and stages it for the installer.
#   pwsh scripts/fetch_libmpv_windows.ps1 [-Out crates/app-tauri/libmpv]
# Result: <Out>/libmpv-2.dll and <Out>/LIBMPV-NOTICE.txt (licence + where the source is). The DLL is loaded at run time by
# crates/immersion-mpv (next to the executable). Only the LGPL build is accepted: a GPL build (the default of most mpv
# builds) must not be shipped with this application; the script fails rather than falling back to it.
param([string]$Out = "crates/app-tauri/libmpv")
$ErrorActionPreference = "Stop"
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch {}   # Windows PowerShell 5.1
$ProgressPreference = "SilentlyContinue"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$headers = @{ "User-Agent" = "immersion-build" }
if ($env:GITHUB_TOKEN) { $headers["Authorization"] = "Bearer $env:GITHUB_TOKEN" }
# Build providers, in order. Only a build whose asset name says "lgpl" is accepted.
$repos = @("shinchiro/mpv-winbuild-cmake", "zhongfly/mpv-winbuild")
$asset = $null; $rel = $null
foreach ($repo in $repos) {
  try { $r = Invoke-RestMethod -Headers $headers -Uri "https://api.github.com/repos/$repo/releases/latest" } catch { Write-Host "${repo}: $($_.Exception.Message)"; continue }
  # mpv-dev-lgpl-x86_64-YYYYMMDD-git-HASH.7z  (not the "-v3" CPU-specific variant, not i686/aarch64, not the GPL "mpv-dev-x86_64-...")
  $a = $r.assets | Where-Object { $_.name -match '^mpv-dev-lgpl-x86_64-\d{8}-git-[0-9a-f]+\.7z$' } | Select-Object -First 1
  if ($a) { $asset = $a; $rel = $r; $from = $repo; break }
  Write-Host "${repo} $($r.tag_name): no LGPL x86_64 libmpv asset. Assets:"; $r.assets | ForEach-Object { Write-Host "  $($_.name)" }
}
if (-not $asset) { throw "No LGPL x86_64 libmpv build found in: $($repos -join ', '). Refusing to fall back to a GPL build." }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("libmpv-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$archive = Join-Path $tmp $asset.name
Write-Host "Downloading $($asset.name) ($($asset.size) bytes) from $from, release $($rel.tag_name)"
Invoke-WebRequest -Headers $headers -Uri $asset.browser_download_url -OutFile $archive
$sha = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLower()
Write-Host "SHA-256 of the archive: $sha"
$x = Join-Path $tmp "x"
New-Item -ItemType Directory -Force -Path $x | Out-Null
$sevenZip = Get-Command 7z -ErrorAction SilentlyContinue
if (-not $sevenZip -and (Test-Path "$env:ProgramFiles\7-Zip\7z.exe")) { $sevenZip = "$env:ProgramFiles\7-Zip\7z.exe" }
if ($sevenZip) { & $sevenZip x -y "-o$x" $archive | Out-Null } else { tar -xf $archive -C $x }   # bsdtar (Windows 10+) reads .7z
if ($LASTEXITCODE -ne 0) { throw "Extraction failed (install 7-Zip)" }
$dll = Get-ChildItem -Recurse -Path $x -Filter "libmpv-2.dll" | Select-Object -First 1
if (-not $dll) { throw "libmpv-2.dll not found in the archive" }
Copy-Item $dll.FullName (Join-Path $Out "libmpv-2.dll") -Force
@"
libmpv (libmpv-2.dll) — mpv's client library, LGPL v2.1 or later build.
Project: https://mpv.io  — source: https://github.com/mpv-player/mpv
Windows build: https://github.com/$from (release $($rel.tag_name), $($asset.name), SHA-256 $sha).
The library is loaded at run time as a separate file: you may replace libmpv-2.dll by another build compatible with mpv's
client API 2.x (for instance one you compiled from the source above).
"@ | Set-Content -Encoding UTF8 (Join-Path $Out "LIBMPV-NOTICE.txt")
Remove-Item -Recurse -Force $tmp
Write-Host "OK: $(Join-Path $Out 'libmpv-2.dll') ($((Get-Item (Join-Path $Out 'libmpv-2.dll')).Length) bytes)"
