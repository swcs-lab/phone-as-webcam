param(
    [string]$Dll = (Join-Path $PSScriptRoot 'build\bin\phone_as_webcam_vcam.dll')
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Dll)) {
    throw "Virtual camera DLL not found: $Dll. Run build.ps1 first."
}
$Dll = (Resolve-Path -LiteralPath $Dll).Path
$regsvr32 = Join-Path $env:SystemRoot 'System32\regsvr32.exe'

$proc = Start-Process -FilePath $regsvr32 -ArgumentList @('/s', "`"$Dll`"") -Wait -PassThru -NoNewWindow
if ($proc.ExitCode -ne 0) {
    throw ("regsvr32 registration failed (exit code 0x{0:X8})" -f $proc.ExitCode)
}

$filterClsid = '{0F241BBE-9594-467C-8A75-FC7EB34C4E83}'
$categoryClsid = '{860BB310-5D01-11d0-BD3B-00A0C911CE86}'
$classKey = "HKCU:\Software\Classes\CLSID\$filterClsid"
$instanceKey = "HKCU:\Software\Classes\CLSID\$categoryClsid\Instance\$filterClsid"

$inprocProps = Get-ItemProperty -LiteralPath "$classKey\InprocServer32" -ErrorAction Stop
$inproc = $inprocProps.'(default)'
if ($inproc -ne $Dll) {
    throw "Registered InprocServer32 path '$inproc' does not match '$Dll'"
}
if ($inprocProps.ThreadingModel -ne 'Both') {
    throw "Unexpected ThreadingModel '$($inprocProps.ThreadingModel)'"
}
$instanceProps = Get-ItemProperty -LiteralPath $instanceKey -ErrorAction Stop
$friendly = $instanceProps.FriendlyName
if ($friendly -ne 'phone-as-webcam Virtual Camera') {
    throw "Unexpected FriendlyName '$friendly'"
}
if ($instanceProps.CLSID -ne $filterClsid) {
    throw "Unexpected instance CLSID '$($instanceProps.CLSID)'"
}

Write-Output "Registered per-user (HKCU): $friendly"
Write-Output "  CLSID:        $filterClsid"
Write-Output "  InprocServer: $inproc"
Write-Output "  Category:     VideoInputDeviceCategory $categoryClsid"
