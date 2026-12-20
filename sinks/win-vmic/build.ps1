param(
    [ValidateSet('Release', 'Debug')]
    [string]$Configuration = 'Release',
    [switch]$Clean,
    [switch]$SkipWriter,
    [string]$WdkVersion = '',
    [string]$WdkNuGetVersion = '10.0.26100.6584',
    [string]$WdkNuGetRoot = ''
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
        return $null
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
        if ((Test-Path -LiteralPath (Join-Path $km 'portcls.h')) -and
            (Test-Path -LiteralPath (Join-Path $km 'wdm.h')) -and
            (Test-Path -LiteralPath (Join-Path $km 'ks.h'))) {
            return $version
        }
    }
    return $null
}

# Pinned SHA-256 of Microsoft.Windows.WDK.x64 10.0.26100.6584 from nuget.org.
$script:WdkNuGetSha256 = 'C393D03DFB640B5C92F546B32F6770EF68CD3AAF691956E7D66D8E2C28A1B55E'

function Assert-NoReparsePathSimple([string]$Path) {
    $full = [System.IO.Path]::GetFullPath($Path)
    $cursor = $full
    while ($cursor) {
        if (Test-Path -LiteralPath $cursor) {
            $attr = [System.IO.File]::GetAttributes($cursor)
            if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing reparse point (junction/symlink): $cursor"
            }
        }
        $parent = Split-Path -Parent $cursor
        if (-not $parent -or $parent -eq $cursor) { break }
        $cursor = $parent
    }
}

function Find-WdkNuGetInRoot([string]$CandidateRoot) {
    if (-not $CandidateRoot) { return $null }
    $probe = Join-Path $CandidateRoot 'Include'
    if (-not (Test-Path -LiteralPath $probe)) { return $null }
    $found = Get-ChildItem -LiteralPath $probe -Directory |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'km\portcls.h') } |
        Sort-Object { try { [version]$_.Name } catch { [version]'0.0.0.0' } } -Descending |
        Select-Object -First 1
    if (-not $found) { return $null }
    $lib = Join-Path $CandidateRoot "Lib\$($found.Name)\km\x64"
    if (-not (Test-Path -LiteralPath (Join-Path $lib 'portcls.lib'))) { return $null }
    return @{ Root = $CandidateRoot; Version = $found.Name }
}

# The WDK NuGet package contains the km\ headers/libs/tools without requiring a
# machine-wide WDK install or administrator rights. Used as a fallback when the
# full WDK Visual Studio toolset is not present (cached under
# %LOCALAPPDATA%\phone-as-webcam\wdk-nuget; override only explicitly with
# -WdkNuGetRoot).
function Get-WdkNuGetContent([string]$ExplicitRoot, [string]$NuGetVersion) {
    $candidates = @()
    if ($ExplicitRoot) { $candidates += $ExplicitRoot }
    $cacheBase = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'phone-as-webcam\wdk-nuget' } else { Join-Path $env:TEMP 'phone-as-webcam-wdk-nuget' }
    $candidates += (Join-Path $cacheBase 'pkg\c')
    foreach ($candidate in $candidates) {
        Assert-NoReparsePathSimple $candidate
        $found = Find-WdkNuGetInRoot $candidate
        if ($found) { return $found }
    }
    if ($NuGetVersion -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') {
        throw "Invalid -WdkNuGetVersion '$NuGetVersion'."
    }
    if ($NuGetVersion -ne '10.0.26100.6584') {
        throw "Pinned NuGet WDK hash is for 10.0.26100.6584; pass -WdkNuGetRoot for another version (hash verification is required)."
    }
    $nugetDir = $cacheBase
    $zip = Join-Path $nugetDir 'microsoft.windows.wdk.x64.nupkg'
    $extract = Join-Path $nugetDir 'pkg'
    $url = "https://api.nuget.org/v3-flatcontainer/microsoft.windows.wdk.x64/$NuGetVersion/microsoft.windows.wdk.x64.$NuGetVersion.nupkg"
    Assert-NoReparsePathSimple $nugetDir
    if (-not (Test-Path -LiteralPath $nugetDir)) {
        New-Item -ItemType Directory -Path $nugetDir | Out-Null
    }
    if (Test-Path -LiteralPath $zip) {
        Assert-NoReparsePathSimple $zip
        $existing = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        if ($existing -ne $script:WdkNuGetSha256) {
            Remove-Item -LiteralPath $zip -Force
        }
    }
    if (-not (Test-Path -LiteralPath $zip)) {
        Write-Output "NuGet WDK package not cached; downloading $url ..."
        Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    }
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
    if ($hash -ne $script:WdkNuGetSha256) {
        Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue
        throw "NuGet WDK package SHA-256 mismatch: expected $($script:WdkNuGetSha256), got $hash"
    }
    if (Test-Path -LiteralPath $extract) {
        Assert-NoReparsePathSimple $extract
        Remove-Item -LiteralPath $extract -Recurse -Force
    }
    Expand-Archive -LiteralPath $zip -DestinationPath $extract -Force
    $found = Find-WdkNuGetInRoot (Join-Path $extract 'c')
    if (-not $found) {
        throw "Extracted NuGet WDK package does not contain km\portcls.h + portcls.lib."
    }
    return $found
}

function Build-DriverWithNuGetWdk([string]$DevCmd, [string]$WdkContent, [string]$WdkVersionDir,
                                  [string]$OutputDir, [string]$ObjOutputDir, [string]$Configuration) {
    $include = Join-Path $WdkContent "Include\$WdkVersionDir"
    $lib = Join-Path $WdkContent "Lib\$WdkVersionDir\km\x64"
    $srcDir = Join-Path $root 'src'
    $outSys = Join-Path $OutputDir 'phone_as_webcam_vmic.sys'
    $objDirLocal = $ObjOutputDir.TrimEnd('\')
    $sources = @('driver.cpp', 'wave_rt_miniport.cpp', 'topology_miniport.cpp', 'paw_pcm_source.cpp')
    $sourceArgs = ($sources | ForEach-Object { "`"$(Join-Path $srcDir $_)`"" }) -join ' '
    $objArgs = ($sources | ForEach-Object {
        "`"$(Join-Path $objDirLocal ([System.IO.Path]::ChangeExtension($_, '.obj')))`""
    }) -join ' '
    $optFlags = if ($Configuration -eq 'Release') { '/O2' } else { '/Od /DDBG=1 /Zi' }
    $linkDebug = if ($Configuration -eq 'Debug') { '/DEBUG' } else { '' }
    $cmdLine = "`"$DevCmd`" -arch=x64 -host_arch=x64 -no_logo && " +
        "cl /nologo /c /W4 /WX /kernel /std:c++17 /GR- /EHs-c- /D_AMD64_ /DAMD64 $optFlags " +
        "/I`"$include\km`" /I`"$include\shared`" /I`"$srcDir`" " +
        "/Fo:`"$objDirLocal\\`" $sourceArgs && " +
        "link /nologo /DRIVER /SUBSYSTEM:NATIVE /INTEGRITYCHECK /ENTRY:GsDriverEntry /NODEFAULTLIB $linkDebug " +
        "/LIBPATH:`"$lib`" /OUT:`"$outSys`" $objArgs " +
        "portcls.lib ntoskrnl.lib hal.lib ks.lib BufferOverflowK.lib && exit /b %ERRORLEVEL%"
    if (-not (Test-Path -LiteralPath $ObjOutputDir)) {
        New-Item -ItemType Directory -Path $ObjOutputDir | Out-Null
    }
    cmd.exe /c $cmdLine
    if ($LASTEXITCODE -ne 0) {
        throw "NuGet-WDK driver build failed with exit code $LASTEXITCODE."
    }
    return $outSys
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
    $nugetWdk = $null
    if ($wdk) {
        Write-Output "WDK headers: $wdk"
        if (-not (Test-Path -LiteralPath $msbuild)) {
            throw "MSBuild not found at '$msbuild'."
        }
    } else {
        $nugetWdk = Get-WdkNuGetContent -ExplicitRoot $WdkNuGetRoot -NuGetVersion $WdkNuGetVersion
        Write-Output "Local km\ WDK headers not installed; using NuGet WDK $($nugetWdk.Version) at $($nugetWdk.Root)"
    }

    # Validate the build directory (reparse point / non-directory refusal) on
    # every invocation, not only with -Clean, before writing anything under it.
    # -Clean removes only bin\ and obj\, preserving build\certs\ and cached files.
    Assert-SafeBuildDir $buildDir
    if ($Clean) {
        foreach ($cleanDir in @($binDir, $objDir)) {
            if (Test-Path -LiteralPath $cleanDir) {
                Remove-Item -LiteralPath $cleanDir -Recurse -Force
            }
        }
    }
    foreach ($dir in @($buildDir, $binDir, $objDir)) {
        if (-not (Test-Path -LiteralPath $dir)) {
            New-Item -ItemType Directory -Path $dir | Out-Null
        }
    }

    # --- Kernel driver -------------------------------------------------------
    $project = Join-Path $root 'src\driver.vcxproj'
    if (-not (Test-Path -LiteralPath $project)) {
        throw "Missing driver project: $project"
    }
    if ($wdk) {
        Write-Output "Building driver ($Configuration|x64) with WDK $wdk..."
        & $msbuild $project "/p:Configuration=$Configuration" '/p:Platform=x64' `
            "/p:WindowsTargetPlatformVersion=$wdk" '/m' '/nologo' '/verbosity:minimal'
        if ($LASTEXITCODE -ne 0) {
            throw ("MSBuild failed with exit code $LASTEXITCODE. Check that the WDK Visual Studio " +
                'extension is installed and that the driver sources match the installed WDK headers ' +
                '(see README.md / VERIFICATION.md).')
        }
    } else {
        $driverObj = Join-Path $objDir "driver\$Configuration"
        if (-not (Test-Path -LiteralPath $driverObj)) {
            New-Item -ItemType Directory -Path $driverObj | Out-Null
        }
        Write-Output "Building driver ($Configuration|x64) with NuGet WDK $($nugetWdk.Version)..."
        [void](Build-DriverWithNuGetWdk -DevCmd $devCmd -WdkContent $nugetWdk.Root `
            -WdkVersionDir $nugetWdk.Version -OutputDir $binDir -ObjOutputDir $driverObj `
            -Configuration $Configuration)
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
    Get-ChildItem -LiteralPath $binDir -File |
        Select-Object Name, Length, LastWriteTime |
        Format-Table -AutoSize | Out-String | Write-Output
    Write-Output ''
    Write-Output 'NOTE: the driver was compiled against the local or NuGet WDK; it has not been test-signed or installed by this script.'
    Write-Output 'Next: sign.ps1 (test or production certificate), then install.ps1 from an elevated prompt.'
    exit 0
} catch {
    Write-Error $_
    exit 1
}
