param(
    [ValidateSet('Release', 'Debug')]
    [string]$Configuration = 'Release',
    [switch]$Clean,
    [switch]$SkipWriter,
    [string]$WdkVersion = ''
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$buildDir = Join-Path $root 'build'
$binDir = Join-Path $buildDir 'bin'
$objDir = Join-Path $buildDir 'obj'
$infDir = Join-Path $root 'inf'
$toolsDir = Join-Path $root 'tools'

function Find-VsDevCmd {
    $candidates = @(
        (Join-Path $env:ProgramFiles 'Microsoft Visual Studio\2022\Enterprise\Common7\Tools\VsDevCmd.bat'),
        (Join-Path $env:ProgramFiles 'Microsoft Visual Studio\2022\Professional\Common7\Tools\VsDevCmd.bat'),
        (Join-Path $env:ProgramFiles 'Microsoft Visual Studio\2022\Community\Common7\Tools\VsDevCmd.bat'),
        (Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'),
        (Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\2022\Community\Common7\Tools\VsDevCmd.bat')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            return $candidate
        }
    }
    throw 'Visual Studio 2022 (Build Tools or IDE) not found. Install the Desktop development with C++ workload.'
}

function Find-Wdk([string]$Requested) {
    $kitsRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
    $includeRoot = Join-Path $kitsRoot 'Include'
    if (-not (Test-Path -LiteralPath $includeRoot)) {
        throw "Windows Kits include directory not found at '$includeRoot'. Install the Windows 10/11 SDK and WDK."
    }
    if ($Requested) {
        if ($Requested -notmatch '^\d+\.\d+\.\d+\.\d+$') {
            throw "Invalid -WdkVersion '$Requested' (expected form 10.0.26100.0)."
        }
        $versions = @($Requested)
    } else {
        $versions = @(Get-ChildItem -LiteralPath $includeRoot -Directory |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0.0.0' } } -Descending |
            ForEach-Object { $_.Name })
    }
    foreach ($version in $versions) {
        $km = Join-Path $includeRoot (Join-Path $version 'km')
        $portCls = Join-Path $km 'portcls.h'
        $wdm = Join-Path $km 'wdm.h'
        $ks = Join-Path $km 'ks.h'
        if ((Test-Path -LiteralPath $portCls) -and (Test-Path -LiteralPath $wdm) -and (Test-Path -LiteralPath $ks)) {
            return $version
        }
    }
    throw ("Windows Driver Kit (WDK) kernel-mode headers were not found under '$includeRoot\*\km' " +
        '(need portcls.h, wdm.h, ks.h). The Windows SDK alone is not enough: install the WDK ' +
        '(matching the SDK version) and the WDK Visual Studio extension from Microsoft, then re-run. ' +
        'No driver can be built without the WDK.')
}

function Assert-SafeBuildDir([string]$Path) {
    $full = [System.IO.Path]::GetFullPath($Path)
    $rootFull = [System.IO.Path]::GetFullPath($root).TrimEnd('\') + '\'
    if (-not $full.StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to clean path outside this project: $full"
    }
    if ($full.TrimEnd('\') -ine ($rootFull + 'build')) {
        throw "Refusing to clean unexpected path: $full"
    }
    if (Test-Path -LiteralPath $full) {
        $attr = [System.IO.File]::GetAttributes($full)
        if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Refusing to clean reparse point (junction/symlink): $full"
        }
        if (($attr -band [System.IO.FileAttributes]::Directory) -eq 0) {
            throw "Refusing to clean non-directory: $full"
        }
    }
    foreach ($child in @('bin', 'obj')) {
        $childPath = Join-Path $full $child
        if (Test-Path -LiteralPath $childPath) {
            $childAttr = [System.IO.File]::GetAttributes($childPath)
            if (($childAttr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing to use reparse point (junction/symlink): $childPath"
            }
            if (($childAttr -band [System.IO.FileAttributes]::Directory) -eq 0) {
                throw "Expected a directory: $childPath"
            }
        }
    }
}

try {
    $devCmd = Find-VsDevCmd
    $vsRoot = Split-Path (Split-Path (Split-Path $devCmd)) -Parent
    $msbuild = Join-Path $vsRoot 'MSBuild\Current\Bin\MSBuild.exe'

    $wdk = Find-Wdk $WdkVersion
    Write-Output "WDK headers: $wdk"

    if (-not (Test-Path -LiteralPath $msbuild)) {
        throw "MSBuild not found at '$msbuild'."
    }

    # Validate the build directory (reparse point / non-directory refusal) on
    # every invocation, not only with -Clean, before writing anything under it.
    Assert-SafeBuildDir $buildDir
    if ($Clean -and (Test-Path -LiteralPath $buildDir)) {
        Remove-Item -LiteralPath $buildDir -Recurse -Force
    }
    foreach ($dir in @($buildDir, $binDir, $objDir)) {
        if (-not (Test-Path -LiteralPath $dir)) {
            New-Item -ItemType Directory -Path $dir | Out-Null
        }
    }

    # --- Kernel driver (MSBuild + WDK Visual Studio integration) -------------
    $project = Join-Path $root 'src\driver.vcxproj'
    if (-not (Test-Path -LiteralPath $project)) {
        throw "Missing driver project: $project"
    }
    Write-Output "Building driver ($Configuration|x64) with WDK $wdk..."
    & $msbuild $project "/p:Configuration=$Configuration" '/p:Platform=x64' `
        "/p:WindowsTargetPlatformVersion=$wdk" '/m' '/nologo' '/verbosity:minimal'
    if ($LASTEXITCODE -ne 0) {
        throw ("MSBuild failed with exit code $LASTEXITCODE. Check that the WDK Visual Studio " +
            'extension is installed and that the driver sources match the installed WDK headers ' +
            '(see README.md / VERIFICATION.md TODO(WDK) items).')
    }
    $driver = Join-Path $binDir 'phone_as_webcam_vmic.sys'
    if (-not (Test-Path -LiteralPath $driver)) {
        throw "Build completed but expected output is missing: $driver"
    }

    Copy-Item -LiteralPath (Join-Path $infDir 'phone_as_webcam_vmic.inf') -Destination (Join-Path $binDir 'phone_as_webcam_vmic.inf') -Force

    # --- User-mode synthetic PCM writer (cl.exe via VsDevCmd) ----------------
    if (-not $SkipWriter) {
        $writerSrc = Join-Path $toolsDir 'paw_audio_shm_writer.cpp'
        if (-not (Test-Path -LiteralPath $writerSrc)) {
            throw "Missing writer source: $writerSrc"
        }
        $writerObj = Join-Path $objDir 'writer'
        if (-not (Test-Path -LiteralPath $writerObj)) {
            New-Item -ItemType Directory -Path $writerObj | Out-Null
        }
        $writerExe = Join-Path $binDir 'paw_audio_shm_writer.exe'
        # Keep a non-quote token at the very end: cmd.exe /c strips outer quotes
        # when a command line both starts and ends with a quote, which breaks
        # paths such as "C:\Program Files (x86)\...".
        $cmdLine = "`"$devCmd`" -arch=x64 -host_arch=x64 -no_logo && " +
            "cl /nologo /W4 /WX /EHsc /std:c++17 /DUNICODE /D_UNICODE " +
            "/I`"$(Join-Path $root 'src')`" `"$writerSrc`" " +
            "/Fe:`"$writerExe`" /Fo:`"$writerObj\\`" && exit /b %ERRORLEVEL%"
        cmd.exe /c $cmdLine
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to build paw_audio_shm_writer.exe (exit code $LASTEXITCODE)."
        }
        if (-not (Test-Path -LiteralPath $writerExe)) {
            throw "Expected build output missing: $writerExe"
        }
    }

    Write-Output ''
    Write-Output 'Build outputs:'
    Get-ChildItem -LiteralPath $binDir -File | Select-Object Name, Length, LastWriteTime
    Write-Output ''
    Write-Output 'NOTE: the driver was compiled against the local WDK; it has not been test-signed or installed by this script.'
    Write-Output 'Next: sign.ps1 (test or production certificate), then install.ps1 from an elevated prompt.'
    exit 0
} catch {
    Write-Error $_
    exit 1
}
