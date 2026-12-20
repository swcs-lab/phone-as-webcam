param(
    [switch]$TestSign,
    [string]$CertThumbprint = '',
    [switch]$MachineStore,
    [string]$TimestampUrl = '',
    [string]$Os = '10_X64',
    [switch]$SkipCatalog,
    [string]$SignToolPath = '',
    [string]$Inf2CatPath = '',
    [string]$BuildDir = ''
)

# Signs the driver package produced by build.ps1.
#   Test-signing:  sign.ps1 -TestSign -CertThumbprint <40-hex> [-MachineStore]
#   Production:    sign.ps1 -CertThumbprint <40-hex> [-MachineStore] [-TimestampUrl <url>]
#
# Security posture:
#   - Only certificate thumbprints from an existing Windows certificate store
#     are accepted. No PFX files, no passwords, no generated keys, no secrets
#     are created or written by this script.
#   - The script never enables test-signing (bcdedit), never imports a
#     certificate and never installs anything. Those are explicit manual steps
#     documented in README.md / VERIFICATION.md.
#   - No file is touched until the cert, signtool and (unless -SkipCatalog)
#     inf2cat have been found.

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$infName = 'phone_as_webcam_vmic.inf'
$sysName = 'phone_as_webcam_vmic.sys'
$catName = 'phone_as_webcam_vmic.cat'
# Pinned SHA-256 of Inf2Cat.exe from NuGet WDK 10.0.26100.6584 (the x86 tool
# has no valid Authenticode chain but is required for catalog generation).
$script:PinnedNuGetInf2CatSha256 = 'B594728D38B271979367ABC8060A971B8E42422738009BE126710B1F5DD0FCBC'

function Find-KitTool([string]$Name, [string]$Explicit) {
    if ($Explicit) {
        if (-not (Test-Path -LiteralPath $Explicit)) {
            throw "Tool not found at specified path: $Explicit"
        }
        return $Explicit
    }
    $kitsBin = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (Test-Path -LiteralPath $kitsBin) {
        $found = Get-ChildItem -LiteralPath $kitsBin -Directory |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0.0.0' } } -Descending |
            ForEach-Object { @((Join-Path $_.FullName "x64\$Name"), (Join-Path $_.FullName "x86\$Name")) } |
            Where-Object { Test-Path -LiteralPath $_ } |
            Select-Object -First 1
        if ($found) {
            return $found
        }
    }
    # NuGet WDK fallback (same fixed cache as build.ps1): tools live under c\bin.
    $nugetRoots = @()
    if ($env:LOCALAPPDATA) {
        $nugetRoots += (Join-Path $env:LOCALAPPDATA 'phone-as-webcam\wdk-nuget\pkg\c')
    }
    foreach ($nugetRoot in $nugetRoots) {
        $nugetBin = Join-Path $nugetRoot 'bin'
        if (-not (Test-Path -LiteralPath $nugetBin)) { continue }
        $lookup = Get-ChildItem -LiteralPath $nugetBin -Directory |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0.0.0' } } -Descending |
            ForEach-Object { @((Join-Path $_.FullName "x64\$Name"), (Join-Path $_.FullName "x86\$Name")) } |
            Where-Object { Test-Path -LiteralPath $_ } |
            Select-Object -First 1
        if (-not $lookup) { continue }
        $cursor = [System.IO.Path]::GetFullPath($lookup)
        while ($cursor) {
            if (Test-Path -LiteralPath $cursor) {
                $attr = [System.IO.File]::GetAttributes($cursor)
                if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                    throw "Refusing NuGet WDK tool at reparse point: $cursor"
                }
            }
            $parent = Split-Path -Parent $cursor
            if (-not $parent -or $parent -eq $cursor) { break }
            $cursor = $parent
        }
        if ($Name -ieq 'inf2cat.exe') {
            $toolHash = (Get-FileHash -LiteralPath $lookup -Algorithm SHA256).Hash
            if ($toolHash -eq $script:PinnedNuGetInf2CatSha256) {
                return $lookup
            }
            throw "Refusing Inf2Cat.exe from NuGet cache: SHA-256 mismatch (expected $($script:PinnedNuGetInf2CatSha256), got $toolHash)."
        }
        $sig = Get-AuthenticodeSignature -LiteralPath $lookup
        if ($sig.Status -eq 'Valid' -and $sig.SignerCertificate -and
            $sig.SignerCertificate.Subject -match 'Microsoft Corporation') {
            return $lookup
        }
        throw "Refusing NuGet WDK tool with untrusted signature: $lookup (status=$($sig.Status))."
    }
    $onPath = Get-Command $Name -ErrorAction SilentlyContinue
    if ($onPath) {
        return $onPath.Source
    }
    return $null
}

function Assert-NoReparseInPath([string]$Path) {
    $full = [System.IO.Path]::GetFullPath($Path).TrimEnd('\')
    $cursor = $full
    while ($cursor) {
        if (Test-Path -LiteralPath $cursor) {
            $attr = [System.IO.File]::GetAttributes($cursor)
            if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing to use reparse point (junction/symlink): $cursor"
            }
            if ($cursor -ieq $full -and ($attr -band [System.IO.FileAttributes]::Directory) -eq 0) {
                throw "Expected a directory: $full"
            }
        }
        $parent = Split-Path -Parent $cursor
        if (-not $parent -or $parent -eq $cursor) { break }
        $cursor = $parent
    }
}

try {
    $binDir = if ($BuildDir) { [System.IO.Path]::GetFullPath($BuildDir) } else { Join-Path $root 'build\bin' }
    Assert-NoReparseInPath (Join-Path $root 'build')
    Assert-NoReparseInPath $binDir
    $sysPath = Join-Path $binDir $sysName
    $infPath = Join-Path $binDir $infName
    $catPath = Join-Path $binDir $catName

    if (-not (Test-Path -LiteralPath $sysPath)) {
        throw "Driver output missing: $sysPath. Run build.ps1 first."
    }
    $srcInf = Join-Path $root 'inf\phone_as_webcam_vmic.inf'
    $needInfCopy = $false
    if (-not (Test-Path -LiteralPath $infPath)) {
        if (-not (Test-Path -LiteralPath $srcInf)) {
            throw "INF missing from build output and from $srcInf."
        }
        $needInfCopy = $true
    }

    $thumb = ($CertThumbprint -replace '\s', '').ToUpperInvariant()
    if (-not $thumb) {
        throw ('-CertThumbprint is required (40 hex characters of an existing code-signing ' +
            'certificate in Cert:\CurrentUser\My, or Cert:\LocalMachine\My with -MachineStore). ' +
            'See README.md "Signing" for creating and trusting a test certificate.')
    }
    if ($thumb -notmatch '^[0-9A-F]{40}\z') {
        throw 'Invalid -CertThumbprint: expected exactly 40 hexadecimal characters.'
    }

    $storeName = if ($MachineStore) { 'LocalMachine' } else { 'CurrentUser' }
    $storePath = "Cert:\$storeName\My"
    $cert = Get-ChildItem -Path $storePath -ErrorAction SilentlyContinue |
        Where-Object { $_.Thumbprint -eq $thumb } |
        Select-Object -First 1
    if (-not $cert) {
        throw "Certificate $thumb not found in $storePath. Import the test or production code-signing certificate first (no secrets are handled by this script)."
    }
    if (-not $cert.HasPrivateKey) {
        throw "Certificate $thumb in $storePath has no private key available for signing."
    }
    $codeSigningOid = '1.3.6.1.5.5.7.3.3'
    $ekuOids = @($cert.EnhancedKeyUsageList | ForEach-Object {
        if ($_.ObjectId -is [string]) { $_.ObjectId } else { $_.ObjectId.Value }
    })
    if ($ekuOids -notcontains $codeSigningOid) {
        throw "Certificate $thumb does not have the Code Signing EKU ($codeSigningOid)."
    }
    $now = Get-Date
    if ($now -lt $cert.NotBefore -or $now -gt $cert.NotAfter) {
        throw "Certificate $thumb is not currently valid (NotBefore=$($cert.NotBefore), NotAfter=$($cert.NotAfter))."
    }

    $signtool = Find-KitTool -Name 'signtool.exe' -Explicit $SignToolPath
    if (-not $signtool) {
        throw 'signtool.exe not found. Install the Windows SDK (it was not found under Windows Kits\10\bin\*\x64 or on PATH).'
    }

    $inf2cat = $null
    if (-not $SkipCatalog) {
        $inf2cat = Find-KitTool -Name 'inf2cat.exe' -Explicit $Inf2CatPath
        if (-not $inf2cat) {
            throw ('inf2cat.exe not found (WDK tool, usually Windows Kits\10\bin\<ver>\x64\inf2cat.exe). ' +
                'Install the WDK, or pass -SkipCatalog to sign an existing catalog.')
        }
    } elseif (-not (Test-Path -LiteralPath $catPath)) {
        throw "-SkipCatalog was set but no catalog exists at $catPath."
    }

    function Invoke-Native([string]$FilePath, [string[]]$Arguments, [string]$What) {
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            $output = & $FilePath @Arguments 2>&1 | Out-String
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previous
        }
        if ($code -ne 0) {
            throw "$What failed with exit code $code.`n$output"
        }
        if ($output.Trim()) {
            Write-Output $output.Trim()
        }
    }

    $signArgs = @('sign', '/fd', 'SHA256', '/sha1', $thumb, '/s', 'My')
    if ($MachineStore) {
        $signArgs += '/sm'
    }
    if ($TimestampUrl) {
        if ($TimestampUrl -notmatch '^https://') {
            throw "Invalid -TimestampUrl '$TimestampUrl' (expected an https:// RFC 3161 timestamp URL)."
        }
        $signArgs += @('/tr', $TimestampUrl, '/td', 'SHA256')
    }

    # All inputs are validated; only now touch files (copy INF into build dir
    # if build.ps1 did not already place it there).
    if ($needInfCopy) {
        Copy-Item -LiteralPath $srcInf -Destination $infPath -Force
    }

    # 1. Embed-sign the kernel binary first so the catalog hashes the signed file.
    Write-Output "Signing $sysName with certificate $thumb ($storeName\My)..."
    Invoke-Native -FilePath $signtool -Arguments ($signArgs + @($sysPath)) -What 'signtool sign (sys)'

    # 2. Generate the catalog unless an existing one is being reused.
    #    NOTE: inf2cat runs against the whole build\bin directory, which also
    #    contains paw_audio_shm_writer.exe. If your WDK's inf2cat rejects
    #    unrelated files there, move the writer out or stage only the INF/.sys
    #    into a clean directory and re-run with -BuildDir <that directory>.
    if (-not $SkipCatalog) {
        Write-Output "Generating catalog with inf2cat (OS target: $Os)..."
        Invoke-Native -FilePath $inf2cat -Arguments @("/driver:$binDir", "/os:$Os") -What 'inf2cat'
        if (-not (Test-Path -LiteralPath $catPath)) {
            throw "inf2cat completed but $catPath was not created. Check the OS target (-Os) and INF validity."
        }
    }

    # 3. Sign the catalog (package signature checked by Windows at install).
    Write-Output "Signing $catName..."
    Invoke-Native -FilePath $signtool -Arguments ($signArgs + @($catPath)) -What 'signtool sign (cat)'

    # 4. Verify what we just produced (informational; /pa checks the default policy).
    Write-Output "Verifying signatures..."
    try {
        Invoke-Native -FilePath $signtool -Arguments @('verify', '/v', '/pa', $sysPath) -What 'signtool verify (sys)'
        Invoke-Native -FilePath $signtool -Arguments @('verify', '/v', '/pa', $catPath) -What 'signtool verify (cat)'
    } catch {
        Write-Warning ("signtool verify reported a problem (expected for test-signed packages until the test " +
            "certificate is trusted and test-signing is enabled): $($_.Exception.Message)")
    }

    if ($TestSign) {
        Write-Output ''
        Write-Output 'TEST-SIGNING REMINDERS (not performed by this script - do them manually):'
        Write-Output '  1. The test certificate must be trusted in LocalMachine\Root and LocalMachine\TrustedPublisher.'
        Write-Output '     The public .cer can be exported from the cert store; keep the private key safe.'
        Write-Output '  2. From an elevated prompt: bcdedit /set testsigning on   (then reboot).'
        Write-Output '  3. Some systems require Secure Boot disabled for test-signing; re-enable/remove test-signing afterwards.'
        Write-Output '  4. Test-signed drivers are for development machines only and are not distributable.'
    } else {
        Write-Output ''
        Write-Output 'PRODUCTION SIGNING REMINDER:'
        Write-Output '  A publicly trusted EV/Attestation certificate with portal/WHQL submission may be required'
        Write-Output '  for a driver package to install on standard/enterprise Windows without test-signing.'
        Write-Output '  Submit the signed package for Microsoft attestation/WHQL before release.'
    }
    Write-Output ''
    Write-Output "Signed package files in: $binDir"
    exit 0
} catch {
    Write-Error $_
    exit 1
}
