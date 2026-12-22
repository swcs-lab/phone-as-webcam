<#
.SYNOPSIS
    Build the phone-as-webcam Windows setup, optionally bundling the official
    VB-CABLE installer.

.DESCRIPTION
    The vendor installer is NOT stored in git. To bundle it, pass the path to
    the official, unmodified VB-CABLE x64 setup executable and its pinned
    SHA-256. The script verifies the hash and Authenticode signature, then
    invokes Inno Setup's ISCC.exe with the installer script in this directory.
    Omitting both vendor parameters builds a host-only setup without the
    bundled third-party component (users can install VB-CABLE manually).

    Before distributing a build that includes VB-CABLE, confirm VB-Audio's
    written distribution terms for this exact packaging (see README.md here and
    VB-CABLE-NOTICE.txt).

.EXAMPLE
    ./build-installer.ps1 -AppVersion 0.2.0 `
      -HostExe ..\..\dist\phone-as-webcam-ui.exe `
      -VendorInstallerPath ..\..\vendor\VBCABLE_Setup_x64.exe `
      -VendorInstallerSha256 <64-hex-sha256>

.EXAMPLE
    ./build-installer.ps1 -AppVersion 0.2.0 `
      -HostExe ..\..\dist\phone-as-webcam-ui.exe
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$AppVersion,
    [string]$HostExe = '',
    [string]$VendorInstallerPath = '',
    [string]$VendorInstallerSha256 = '',
    [string]$OutputDir = '',
    [string]$SetupIcon = '',
    [string]$IsccPath = ''
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($HostExe)) {
    $HostExe = Join-Path $PSScriptRoot '..\..\dist\phone-as-webcam-ui.exe'
}
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $PSScriptRoot '..\..\dist'
}
if ([string]::IsNullOrWhiteSpace($SetupIcon)) {
    $SetupIcon = Join-Path $PSScriptRoot '..\..\brand\icon\app.ico'
}

function Resolve-FullPath([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "File not found: $Path"
    }
    return (Resolve-Path -LiteralPath $Path).Path
}

$HostExe = Resolve-FullPath $HostExe
$SetupIcon = Resolve-FullPath $SetupIcon
if (-not (Test-Path -LiteralPath $OutputDir)) {
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
}
$OutputDir = (Resolve-Path -LiteralPath $OutputDir).Path

$hasVendorPath = -not [string]::IsNullOrWhiteSpace($VendorInstallerPath)
$hasVendorHash = -not [string]::IsNullOrWhiteSpace($VendorInstallerSha256)
if ($hasVendorPath -ne $hasVendorHash) {
    throw 'Pass both -VendorInstallerPath and -VendorInstallerSha256, or omit both for a host-only setup.'
}
$includeVendor = 0
$vendorName = ''
if ($hasVendorPath) {
    $VendorInstallerPath = Resolve-FullPath $VendorInstallerPath
    if ($VendorInstallerSha256 -notmatch '^[0-9a-fA-F]{64}$') {
        throw "VendorInstallerSha256 must be exactly 64 hex characters, got '$VendorInstallerSha256'."
    }
    # Pin the vendor artifact: exact SHA-256 and a valid Authenticode signature.
    $actualHash = (Get-FileHash -LiteralPath $VendorInstallerPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualHash -ne $VendorInstallerSha256.ToLowerInvariant()) {
        throw "Vendor installer SHA-256 mismatch. Expected $VendorInstallerSha256, got $actualHash."
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $VendorInstallerPath
    if ($signature.Status -ne 'Valid') {
        throw "Vendor installer Authenticode signature is not valid (status: $($signature.Status))."
    }
    Write-Host "VB-CABLE installer verified: SHA-256 $actualHash"
    Write-Host "Signer: $($signature.SignerCertificate.Subject)"
    if ($signature.SignerCertificate.Subject -notmatch 'VB-Audio|BUREL VINCENT') {
        Write-Warning "Vendor signer subject does not look like VB-Audio/Vincent Burel; verify this is the official VB-Audio package before release."
    }
    $vendorName = Split-Path -Leaf $VendorInstallerPath
    $includeVendor = 1
}

$iss = Join-Path $PSScriptRoot 'phone-as-webcam.iss'
$renameScript = Join-Path $PSScriptRoot 'rename-vbcable-endpoints.ps1'
$noticeFile = Join-Path $PSScriptRoot 'VB-CABLE-NOTICE.txt'

if ([string]::IsNullOrWhiteSpace($IsccPath)) {
    $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($null -ne $command) {
        $IsccPath = $command.Source
    }
}
if ([string]::IsNullOrWhiteSpace($IsccPath)) {
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    )
    $IsccPath = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if ([string]::IsNullOrWhiteSpace($IsccPath) -or -not (Test-Path -LiteralPath $IsccPath)) {
    throw 'ISCC.exe (Inno Setup 6) was not found. Install Inno Setup 6 or pass -IsccPath.'
}

$isccArgs = @(
    "/DAppVersion=$AppVersion",
    "/DSourceExe=$HostExe",
    "/DSetupIcon=$SetupIcon",
    "/DIncludeVendor=$includeVendor",
    "/DRenameScript=$renameScript",
    "/DNoticeFile=$noticeFile",
    "/DOutputDir=$OutputDir"
)
if ($includeVendor -eq 1) {
    $isccArgs += @(
        "/DVendorInstaller=$VendorInstallerPath",
        "/DVendorInstallerName=$vendorName"
    )
}
$isccArgs += $iss
Write-Host "Running Inno Setup: $IsccPath"
& $IsccPath @isccArgs
if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE."
}
Write-Host "Installer output: $OutputDir\$('phone-as-webcam-setup-' + $AppVersion + '.exe')"
