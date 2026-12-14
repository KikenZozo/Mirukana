# Signs a Windows executable using Authenticode (SHA-256).
# Supports:
#   1) $env:MIRUKANA_CERT_PFX (+ optional $env:MIRUKANA_CERT_PASSWORD) for commercial OV/EV or CI certificates
#   2) $env:MIRUKANA_CERT_THUMBPRINT in Cert:\CurrentUser\My
#   3) Automatic self-signed Open-Source CodeSigningCert in Cert:\CurrentUser\My (never modifies LocalMachine/Root stores)
param(
    [Parameter(Mandatory = $true)]
    [string]$ExePath,
    [string]$OutCertPath = ""
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $ExePath)) {
    throw "Target executable not found: $ExePath"
}

$Cert = $null

if ($env:MIRUKANA_CERT_PFX -and (Test-Path $env:MIRUKANA_CERT_PFX)) {
    Write-Host "[Mirukana Sign] Loading PFX certificate from MIRUKANA_CERT_PFX..." -ForegroundColor Cyan
    $Pwd = $env:MIRUKANA_CERT_PASSWORD
    $Flags = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::Exportable
    if ($Pwd) {
        $Cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($env:MIRUKANA_CERT_PFX, $Pwd, $Flags)
    } else {
        $Cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($env:MIRUKANA_CERT_PFX, "", $Flags)
    }
} elseif ($env:MIRUKANA_CERT_THUMBPRINT) {
    Write-Host "[Mirukana Sign] Loading certificate thumbprint $($env:MIRUKANA_CERT_THUMBPRINT) from CurrentUser\My..." -ForegroundColor Cyan
    $Cert = Get-Item "Cert:\CurrentUser\My\$($env:MIRUKANA_CERT_THUMBPRINT)" -ErrorAction Stop
} else {
    $Now = Get-Date
    $Cert = Get-ChildItem "Cert:\CurrentUser\My" -CodeSigningCert |
        Where-Object { $_.Subject -like "*CN=Mirukana*" -and $_.NotAfter -gt $Now } |
        Sort-Object NotAfter -Descending |
        Select-Object -First 1

    if (-not $Cert) {
        Write-Host "[Mirukana Sign] Creating self-signed Authenticode certificate in Cert:\CurrentUser\My..." -ForegroundColor Cyan
        $Cert = New-SelfSignedCertificate `
            -Type CodeSigningCert `
            -Subject "CN=Mirukana Open Source, O=KikenZozo" `
            -FriendlyName "Mirukana Code Signing (Open Source)" `
            -KeyAlgorithm RSA `
            -KeyLength 2048 `
            -HashAlgorithm SHA256 `
            -CertStoreLocation "Cert:\CurrentUser\My" `
            -NotAfter $Now.AddYears(3)
    } else {
        Write-Host "[Mirukana Sign] Reusing existing Authenticode certificate ($($Cert.Thumbprint))..." -ForegroundColor Cyan
    }
}

if ($OutCertPath) {
    $OutDir = Split-Path -Parent $OutCertPath
    if ($OutDir) { New-Item -ItemType Directory -Force -Path $OutDir | Out-Null }
    Export-Certificate -Cert $Cert -FilePath $OutCertPath -Force | Out-Null
    Write-Host "[Mirukana Sign] Exported public certificate: $OutCertPath" -ForegroundColor Green
}

Write-Host "[Mirukana Sign] Signing $ExePath (SHA256)..." -ForegroundColor Cyan
$SigResult = $null
try {
    $SigResult = Set-AuthenticodeSignature -FilePath $ExePath -Certificate $Cert -HashAlgorithm SHA256 -TimestampServer "http://timestamp.digicert.com" -ErrorAction Stop
} catch {
    Write-Warning "Timestamp server unreachable ($($_.Exception.Message)); signing without external timestamp..."
    $SigResult = Set-AuthenticodeSignature -FilePath $ExePath -Certificate $Cert -HashAlgorithm SHA256 -ErrorAction Stop
}

$Check = Get-AuthenticodeSignature -FilePath $ExePath
if (-not $Check.SignerCertificate) {
    throw "Authenticode signature missing on $ExePath"
}

Write-Host "[Mirukana Sign] Signed!" -ForegroundColor Green
Write-Host ("  Subject    : {0}" -f $Check.SignerCertificate.Subject)
Write-Host ("  Thumbprint : {0}" -f $Check.SignerCertificate.Thumbprint)
Write-Host ("  Status     : {0}" -f $Check.Status)
if ($Check.TimeStamperCertificate) {
    Write-Host ("  Timestamp  : {0}" -f $Check.TimeStamperCertificate.Subject)
}
