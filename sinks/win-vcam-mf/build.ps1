param(
    [ValidateSet('Release', 'Debug')]
    [string]$Configuration = 'Release',
    [switch]$Clean
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$buildDir = Join-Path $root 'build'

$devCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
if (-not (Test-Path -LiteralPath $devCmd)) {
    throw "Visual Studio 2022 Build Tools not found at '$devCmd'. Adjust `$devCmd in build.ps1 if installed elsewhere."
}
$cmake = 'C:\Program Files\CMake\bin\cmake.exe'
if (-not (Test-Path -LiteralPath $cmake)) {
    $cmake = (Get-Command cmake -ErrorAction Stop).Source
}

if ($Clean -and (Test-Path -LiteralPath $buildDir)) {
    Remove-Item -LiteralPath $buildDir -Recurse -Force
}

$cmdLine = "`"$devCmd`" -arch=x64 -host_arch=x64 -no_logo && " +
           "`"$cmake`" -S `"$root`" -B `"$buildDir`" -G `"Visual Studio 17 2022`" -A x64 && " +
           "`"$cmake`" --build `"$buildDir`" --config $Configuration --parallel"
cmd.exe /c $cmdLine
if ($LASTEXITCODE -ne 0) {
    throw "Build failed with exit code $LASTEXITCODE"
}

$binDir = Join-Path $buildDir 'bin'
$expected = @('phone_as_webcam_mf_vcam.dll', 'phone-as-webcam-vcam-mf.exe', 'mf-vcam-reader.exe', 'mf-vcam-selftest.exe')
foreach ($name in $expected) {
    $path = Join-Path $binDir $name
    if (-not (Test-Path -LiteralPath $path)) {
        throw "Expected build output missing: $path"
    }
}
Get-ChildItem -LiteralPath $binDir -File | Select-Object Name, Length, LastWriteTime
