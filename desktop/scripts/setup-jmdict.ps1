# Downloads and extracts JMdict (EN/FR/ES/DE/RU), KANJIDIC2, and Kanjium Pitch Accents into data/dict/
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
$DictDir = Join-Path $ProjectRoot "data\dict"
New-Item -ItemType Directory -Force -Path $DictDir | Out-Null

$EngJson   = Join-Path $DictDir "jmdict-eng.json"
$FreJson   = Join-Path $DictDir "jmdict-fre.json"
$SpaJson   = Join-Path $DictDir "jmdict-spa.json"
$GerJson   = Join-Path $DictDir "jmdict-ger.json"
$RusJson   = Join-Path $DictDir "jmdict-rus.json"
$KanjiJson = Join-Path $DictDir "kanjidic2-all.json"
$AccentsTsv = Join-Path $DictDir "accents.txt"

$AllPresent = (Test-Path $EngJson) -and (Test-Path $FreJson) -and (Test-Path $SpaJson) -and (Test-Path $GerJson) -and (Test-Path $RusJson) -and (Test-Path $KanjiJson)

if (-not $AllPresent) {
    Write-Host "[Mirukana] Fetching latest scriptin/jmdict-simplified release..." -ForegroundColor Cyan
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/scriptin/jmdict-simplified/releases/latest" -Headers @{ "User-Agent" = "Mirukana-DictSetup" }

    function Download-And-ExtractJson($Pattern, $TargetJsonPath) {
        if (Test-Path $TargetJsonPath) { return }
        $Asset = $Release.assets | Where-Object { $_.name -match $Pattern -and $_.name -match "\.json\.zip$" } | Select-Object -First 1
        if (-not $Asset) { throw "Asset not found for pattern $Pattern" }

        $TempZip = Join-Path $env:TEMP $Asset.name
        $TempExtract = Join-Path $env:TEMP ("mirukana_" + [System.IO.Path]::GetFileNameWithoutExtension($Asset.name))
        if (Test-Path $TempExtract) { Remove-Item -Recurse -Force $TempExtract }
        New-Item -ItemType Directory -Path $TempExtract | Out-Null

        Write-Host "[Mirukana] Downloading $($Asset.name)..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $TempZip
        Expand-Archive -Path $TempZip -DestinationPath $TempExtract -Force

        $Extracted = Get-ChildItem -Path $TempExtract -Filter "*.json" -Recurse | Select-Object -First 1
        if (-not $Extracted) { throw "JSON not found inside $($Asset.name)" }
        Move-Item -Path $Extracted.FullName -Destination $TargetJsonPath -Force

        Remove-Item -Force $TempZip -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $TempExtract -ErrorAction SilentlyContinue
    }

    Download-And-ExtractJson "^jmdict-eng-\d" $EngJson
    Download-And-ExtractJson "^jmdict-fre-\d" $FreJson
    Download-And-ExtractJson "^jmdict-spa-\d" $SpaJson
    Download-And-ExtractJson "^jmdict-ger-\d" $GerJson
    Download-And-ExtractJson "^jmdict-rus-\d" $RusJson
    Download-And-ExtractJson "^kanjidic2-all-\d" $KanjiJson
} else {
    Write-Host "[Mirukana] Multi-language JMdict + Kanjidic2 already present in $DictDir" -ForegroundColor Green
}

if (-not (Test-Path $AccentsTsv)) {
    Write-Host "[Mirukana] Downloading Kanjium Pitch Accents (accents.txt)..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/mifunetoshiro/kanjium/master/data/source_files/raw/accents.txt" -OutFile $AccentsTsv
} else {
    Write-Host "[Mirukana] Kanjium accents.txt already present in $DictDir" -ForegroundColor Green
}

Write-Host "[Mirukana] All dictionary datasets ready in $DictDir!" -ForegroundColor Green
