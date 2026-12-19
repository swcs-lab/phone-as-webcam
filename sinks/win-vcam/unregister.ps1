param(
    [string]$Dll = (Join-Path $PSScriptRoot 'build\bin\phone_as_webcam_vcam.dll')
)

$ErrorActionPreference = 'Stop'

$filterClsid = '{0F241BBE-9594-467C-8A75-FC7EB34C4E83}'
$categoryClsid = '{860BB310-5D01-11d0-BD3B-00A0C911CE86}'
$classKey = "HKCU:\Software\Classes\CLSID\$filterClsid"
$instanceKey = "HKCU:\Software\Classes\CLSID\$categoryClsid\Instance\$filterClsid"

$usedRegsvr = $false
if (Test-Path -LiteralPath $Dll) {
    $Dll = (Resolve-Path -LiteralPath $Dll).Path
    $regsvr32 = Join-Path $env:SystemRoot 'System32\regsvr32.exe'
    $proc = Start-Process -FilePath $regsvr32 -ArgumentList @('/s', '/u', "`"$Dll`"") -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0) {
        throw ("regsvr32 unregistration failed (exit code 0x{0:X8})" -f $proc.ExitCode)
    }
    $usedRegsvr = $true
} else {
    Write-Warning "DLL not found at '$Dll'; removing the HKCU registration keys directly."
}

# Defensive cleanup of any keys left behind (only the two keys this project owns).
foreach ($key in @($instanceKey, $classKey)) {
    if (Test-Path -LiteralPath $key) {
        Remove-Item -LiteralPath $key -Recurse -Force
    }
}

foreach ($key in @($instanceKey, $classKey)) {
    if (Test-Path -LiteralPath $key) {
        throw "Failed to remove registration key: $key"
    }
}

if ($usedRegsvr) {
    Write-Output 'Unregistered phone-as-webcam Virtual Camera from HKCU.'
} else {
    Write-Output 'Removed leftover HKCU registration keys for phone-as-webcam Virtual Camera.'
}
