param(
    [string]$InfPath = '',
    [string]$UserSid = '',
    [string]$TrustTestCertPath = '',
    [string]$DevconPath = ''
)

# Installs the phone-as-webcam virtual microphone driver package and prepares
# the cross-session PCM directory C:\ProgramData\phone-as-webcam\audio.
#
# Requirements (all checked; this script deliberately fails closed):
#   - Run from an elevated PowerShell (Administrator). No silent UAC prompt.
#   - Driver package built (build.ps1) and signed (sign.ps1): the INF, .sys and
#     .cat must exist together under build\bin.
#   - Test-signing enabled + test certificate trusted is a MANUAL step unless
#     -TrustTestCertPath <cer> is passed explicitly (only accepts a .cer under
#     this project's build\certs directory).
#   - The driver package is compiled/INF-validated/test-signed; runtime behavior
#     still needs verification per README.md and VERIFICATION.md.

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$buildBin = [System.IO.Path]::GetFullPath((Join-Path $root 'build\bin'))
$infName = 'phone_as_webcam_vmic.inf'
$sysName = 'phone_as_webcam_vmic.sys'
$catName = 'phone_as_webcam_vmic.cat'
$hardwareId = 'ROOT\phone_as_webcam_vmic'
# Windows assigns the instance ID when the root device is created (for a MEDIA
# class root device it is typically ROOT\MEDIA\0000), so devices are always
# located by hardware ID, never by a hard-coded instance ID.
$fallbackInstanceId = 'ROOT\PHONE_AS_WEBCAM_VMIC'
# Fixed path: the kernel driver hardcodes \??\C:\ProgramData\phone-as-webcam\audio.
$ipcParent = 'C:\ProgramData\phone-as-webcam'
$ipcDir = Join-Path $ipcParent 'audio'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = ([Security.Principal.WindowsPrincipal]$identity).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
$currentSid = $identity.User.Value
$allowedOwners = @(
    'S-1-5-18',                # NT AUTHORITY\SYSTEM
    'S-1-5-32-544',            # BUILTIN\Administrators
    'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'  # TrustedInstaller
)

function Assert-SafeManagedDirectory([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        return $false
    }
    $attr = [System.IO.File]::GetAttributes($Path)
    if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Refusing to use reparse point (junction/symlink): $Path. Remove it and re-run."
    }
    if (($attr -band [System.IO.FileAttributes]::Directory) -eq 0) {
        throw "Path exists but is not a directory: $Path"
    }
    $ownerSid = (Get-Acl -LiteralPath $Path).GetOwner(
        [System.Security.Principal.SecurityIdentifier]).Value
    if ($ownerSid -notin $allowedOwners) {
        throw "Existing directory '$Path' is owned by untrusted SID $ownerSid. Remove it manually and re-run."
    }
    return $true
}

function Set-ExplicitDirectoryAcl([string]$Path, [hashtable[]]$Rules) {
    # Replace the entire DACL (disable inheritance, drop inherited and any
    # pre-existing explicit ACEs) with only the rules below.
    $acl = New-Object System.Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in $Rules) {
        $sid = New-Object System.Security.Principal.SecurityIdentifier($rule.Sid)
        $rights = [System.Security.AccessControl.FileSystemRights]$rule.Rights
        $inheritance = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor `
            [System.Security.AccessControl.InheritanceFlags]::ObjectInherit
        $propagation = [System.Security.AccessControl.PropagationFlags]::None
        $ace = New-Object System.Security.AccessControl.FileSystemAccessRule(
            $sid, $rights, $inheritance, $propagation,
            [System.Security.AccessControl.AccessControlType]::Allow)
        $acl.AddAccessRule($ace)
    }
    Set-Acl -LiteralPath $Path -AclObject $acl
}

function Initialize-ManagedDirectory([string]$Path, [hashtable[]]$Rules) {
    $exists = Assert-SafeManagedDirectory $Path
    if (-not $exists) {
        New-Item -ItemType Directory -Path $Path | Out-Null
        $ownerSid = (Get-Acl -LiteralPath $Path).GetOwner(
            [System.Security.Principal.SecurityIdentifier]).Value
        if ($ownerSid -notin $allowedOwners) {
            throw "New directory '$Path' has unexpected owner SID $ownerSid."
        }
    }
    Set-ExplicitDirectoryAcl -Path $Path -Rules $Rules
}

function Invoke-Native([string]$FilePath, [string[]]$Arguments, [string]$What, [int[]]$OkCodes = @(0)) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $output = & $FilePath @Arguments 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($code -notin $OkCodes) {
        throw "$What failed with exit code $code.`n$($output.Trim())"
    }
    return $output
}

function Assert-NoReparseChain([string]$RootDir, [string]$RelativePath) {
    # Walks each path component below $RootDir and refuses reparse points (or
    # non-directories) so build\bin / build\certs cannot be redirected.
    $current = [System.IO.Path]::GetFullPath($RootDir).TrimEnd('\')
    foreach ($part in ($RelativePath -split '[\\/]')) {
        if (-not $part) { continue }
        $current = Join-Path $current $part
        if (Test-Path -LiteralPath $current) {
            $attr = [System.IO.File]::GetAttributes($current)
            if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing to use reparse point (junction/symlink) in path: $current"
            }
            if (($attr -band [System.IO.FileAttributes]::Directory) -eq 0) {
                throw "Expected a directory in path: $current"
            }
        }
    }
}

function Assert-RegularFileUnder([string]$Path, [string]$RootDir) {
    $full = [System.IO.Path]::GetFullPath($Path)
    $rootFull = [System.IO.Path]::GetFullPath($RootDir).TrimEnd('\') + '\'
    if (-not $full.StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to use file outside '$RootDir': $full"
    }
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        throw "Required file missing: $full"
    }
    $attr = [System.IO.File]::GetAttributes($full)
    if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Refusing to use reparse point (junction/symlink): $full"
    }
    return $full
}

function Assert-TrustedMicrosoftBinary([string]$Path, [string]$Label) {
    $full = [System.IO.Path]::GetFullPath($Path)
    $cursor = $full
    while ($cursor -and (Test-Path -LiteralPath $cursor)) {
        $attr = [System.IO.File]::GetAttributes($cursor)
        if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Refusing $Label at reparse point: $cursor"
        }
        $parent = Split-Path -Parent $cursor
        if (-not $parent -or $parent -eq $cursor) { break }
        $cursor = $parent
    }
    $sig = Get-AuthenticodeSignature -LiteralPath $full
    if ($sig.Status -ne 'Valid' -or -not $sig.SignerCertificate -or
        $sig.SignerCertificate.Subject -notmatch 'Microsoft Corporation') {
        throw "Refusing ${Label}: not a valid Microsoft-signed binary ($full; status=$($sig.Status))."
    }
    return $full
}

function Find-Devcon {
    if ($DevconPath) {
        if (-not (Test-Path -LiteralPath $DevconPath -PathType Leaf)) {
            throw "DevconPath not found: $DevconPath"
        }
        return Assert-TrustedMicrosoftBinary $DevconPath 'DevconPath'
    }
    $onPath = Get-Command devcon.exe -ErrorAction SilentlyContinue
    if ($onPath) {
        return Assert-TrustedMicrosoftBinary $onPath.Source 'devcon.exe on PATH'
    }
    $kitsTools = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\Tools'
    if (Test-Path -LiteralPath $kitsTools) {
        $found = Get-ChildItem -LiteralPath $kitsTools -Directory -ErrorAction SilentlyContinue |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0.0.0' } } -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\devcon.exe' } |
            Where-Object { Test-Path -LiteralPath $_ } |
            Select-Object -First 1
        if ($found) {
            return Assert-TrustedMicrosoftBinary $found 'WDK devcon.exe'
        }
    }
    return $null
}

function Get-PawInstanceIds {
    # Locate device node(s) by hardware ID, because root-enumerated MEDIA
    # devices get instance IDs like ROOT\MEDIA\0000 rather than ROOT\<hwid>.
    $ids = @()
    try {
        $entities = Get-CimInstance -ClassName Win32_PnPEntity -Filter "DeviceID LIKE 'ROOT%'" -ErrorAction Stop
        foreach ($entity in $entities) {
            $hwids = @($entity.HardwareID)
            if ($hwids -contains $hardwareId) {
                $ids += [string]$entity.DeviceID
            }
        }
    } catch {
        # fall through to pnputil check
    }
    if ($ids.Count -eq 0) {
        try {
            $out = Invoke-Native -FilePath 'pnputil.exe' -Arguments @('/enum-devices', '/instanceid', $fallbackInstanceId) `
                -What 'pnputil enum-devices'
            if ($out -match [regex]::Escape($fallbackInstanceId)) {
                $ids += $fallbackInstanceId
            }
        } catch {
            # not present
        }
    }
    return @($ids | Select-Object -Unique)
}

function Test-DevicePresent {
    return (@(Get-PawInstanceIds).Count -gt 0)
}

try {
    if (-not $isAdmin) {
        throw 'Administrator rights are required. Open an elevated PowerShell (Run as administrator) and re-run install.ps1.'
    }
    if ($env:ProgramData -and ([System.IO.Path]::GetFullPath($env:ProgramData).TrimEnd('\') -ine 'C:\ProgramData')) {
        Write-Warning ("ProgramData is '$env:ProgramData', but the driver always uses C:\ProgramData\phone-as-webcam\audio; " +
            'using the fixed C:\ProgramData path to match the driver.')
    }
    if ($UserSid) {
        if ($UserSid -notmatch '^S-1-\d+(-\d+)+\z') {
            throw 'Invalid -UserSid (expected S-1-... form).'
        }
        $targetSid = $UserSid
    } else {
        $targetSid = $currentSid
    }
    if ($targetSid -notmatch '^S-1-\d+(-\d+)+\z') {
        throw 'Unable to determine the interactive user SID; pass -UserSid S-1-5-21-... explicitly.'
    }
    if (-not $UserSid) {
        Write-Output ("Access on C:\ProgramData\phone-as-webcam\audio will be granted to the current " +
            "elevated account SID ($targetSid). If you elevated with a different administrator " +
            'account, re-run with -UserSid <SID of the interactive user who runs the host>.')
    }

    # --- Validate the package before touching the system ---------------------
    Assert-NoReparseChain -RootDir $root -RelativePath 'build\bin'
    if (-not $InfPath) {
        $InfPath = Join-Path $buildBin $infName
    } else {
        if ([System.IO.Path]::IsPathRooted($InfPath)) {
            $InfPath = [System.IO.Path]::GetFullPath($InfPath)
        } else {
            $InfPath = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).Path $InfPath))
        }
    }
    $infFull = Assert-RegularFileUnder -Path $InfPath -RootDir $buildBin
    $binDir = Split-Path -Parent $infFull
    if ($binDir.TrimEnd('\') -ine $buildBin.TrimEnd('\')) {
        throw "Refusing to install an INF from a subdirectory of build\bin; it must be directly in $buildBin"
    }
    $sysFull = Assert-RegularFileUnder -Path (Join-Path $binDir $sysName) -RootDir $buildBin
    $catFull = Assert-RegularFileUnder -Path (Join-Path $binDir $catName) -RootDir $buildBin
    Write-Output "Package: $infFull"

    # --- Optional explicit test-certificate trust ----------------------------
    if ($TrustTestCertPath) {
        Assert-NoReparseChain -RootDir $root -RelativePath 'build\certs'
        $certRoot = [System.IO.Path]::GetFullPath((Join-Path $root 'build\certs'))
        $certFull = Assert-RegularFileUnder -Path $TrustTestCertPath -RootDir $certRoot
        $certParent = (Split-Path -Parent $certFull).TrimEnd('\')
        if ($certParent -ine $certRoot.TrimEnd('\')) {
            throw "Refusing a test certificate from a subdirectory of build\certs; it must be directly in $certRoot"
        }
        if ([System.IO.Path]::GetExtension($certFull) -ine '.cer') {
            throw '-TrustTestCertPath only accepts a public .cer file (never a .pfx/private key).'
        }
        $certObj = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($certFull)
        if ($certObj.HasPrivateKey) {
            throw '-TrustTestCertPath must be a public certificate only (.cer without a private key), not a PFX/private-key container.'
        }
        Write-Output "Trusting test certificate '$($certObj.Subject)' ($($certObj.Thumbprint)) for this machine (explicit -TrustTestCertPath)."
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            $out1 = & certutil.exe -addstore -f Root $certFull 2>&1 | Out-String
            $code1 = $LASTEXITCODE
            $out2 = & certutil.exe -addstore -f TrustedPublisher $certFull 2>&1 | Out-String
            $code2 = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previous
        }
        if ($code1 -ne 0 -or $code2 -ne 0) {
            throw "Failed to trust test certificate (Root=$code1, TrustedPublisher=$code2).`n$out1`n$out2"
        }
        Write-Warning 'A test certificate is now trusted machine-wide. Remove it after testing (see uninstall.ps1 output / README.md).'
    } else {
        Write-Output 'Test certificates: not installed (pass -TrustTestCertPath build\certs\<name>.cer only if you intend to trust one explicitly).'
    }

    # --- ProgramData directories + ACLs ---------------------------------------
    # Parent: SYSTEM/Administrators full; LOCAL SERVICE and the interactive
    # user read/traverse only. Audio dir: same, but the interactive user (the
    # host publisher runs as that user) may modify. The kernel driver runs as
    # SYSTEM and only reads.
    $parentRules = @(
        @{ Sid = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-19'; Rights = 'ReadAndExecute' },
        @{ Sid = $targetSid; Rights = 'ReadAndExecute' }
    )
    $audioRules = @(
        @{ Sid = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-19'; Rights = 'ReadAndExecute' },
        @{ Sid = $targetSid; Rights = 'Modify' }
    )
    # Note: this replaces the parent DACL with the same explicit rule set used
    # by sinks/win-vcam-mf/register.ps1. Sibling dirs such as shm\ keep their own
    # protected DACLs; any other custom ACE on the parent is dropped.
    Initialize-ManagedDirectory -Path $ipcParent -Rules $parentRules
    Initialize-ManagedDirectory -Path $ipcDir -Rules $audioRules
    Write-Output "Prepared $ipcDir (SYSTEM/Administrators full; interactive user $targetSid modify; LOCAL SERVICE read)."
    Write-Output "Parent ACL for $ipcParent reset to the win-vcam-mf-compatible explicit rule set (sibling shm\ DACLs untouched)."

    # --- Stage the driver package --------------------------------------------
    Write-Output 'Staging driver package with pnputil...'
    $stageOut = Invoke-Native -FilePath 'pnputil.exe' -Arguments @('/add-driver', $infFull, '/install') `
        -What 'pnputil add-driver' -OkCodes @(0, 259, 3010)
    if ($stageOut.Trim()) {
        Write-Output $stageOut.Trim()
    }

    # --- Create/start the root device node if needed --------------------------
    if (-not (Test-DevicePresent)) {
        $devcon = Find-Devcon
        if ($devcon) {
            Write-Output "Root device node not present; creating it with devcon: $devcon install ..."
            $devconOut = Invoke-Native -FilePath $devcon -Arguments @('install', $infFull, $hardwareId) `
                -What 'devcon install'
            if ($devconOut.Trim()) {
                Write-Output $devconOut.Trim()
            }
        } else {
            throw ("The driver package was staged, but no '$hardwareId' device node exists and devcon.exe " +
                'was not found. Create the device manually, e.g. install the WDK and run: ' +
                "devcon install `"$infFull`" $hardwareId  (or Device Manager > Add legacy hardware).")
        }
    }

    if (-not (Test-DevicePresent)) {
        throw "Driver package staged but no device with hardware ID '$hardwareId' is present. Check pnputil output and Event Viewer (SetupAPI / Kernel-PnP); a reboot may be required (exit code 3010)."
    }
    Write-Output ("Device node(s): " + ((Get-PawInstanceIds) -join ', '))

    Write-Output ''
    Write-Output 'Install complete. Next checks (see VERIFICATION.md):'
    Write-Output '  1. Settings > System > Sound > Input: expect "phone-as-webcam Microphone" (or reboot once if not shown yet).'
    Write-Output '  2. Start the synthetic test tone:'
    Write-Output "     & `"$(Join-Path $buildBin 'paw_audio_shm_writer.exe')`" --seconds 15 --tone 440"
    Write-Output '  3. Windows Sound Recorder / Voice Recorder: record and play back with the new input selected.'
    Write-Output '  4. With no writer running, capture must be silence. Check Event Viewer > Windows Logs > System.'
    exit 0
} catch {
    Write-Error $_
    exit 1
}
