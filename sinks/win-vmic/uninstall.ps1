param(
    [switch]$KeepAudioDirectory
)

# Removes the phone-as-webcam virtual microphone device, its staged driver
# package and the C:\ProgramData\phone-as-webcam\audio directory.
#
# Requirements:
#   - Run from an elevated PowerShell (Administrator).
#   - Does NOT remove test certificates (printed as a manual step) and does NOT
#     turn test-signing off (manual: bcdedit /set testsigning off + reboot).
#   - Never follows reparse points, never deletes outside audio\, and leaves
#     C:\ProgramData\phone-as-webcam and its shm\ sibling (the virtual camera
#     data) in place when other content exists.

$ErrorActionPreference = 'Stop'
$infName = 'phone_as_webcam_vmic.inf'
$hardwareId = 'ROOT\phone_as_webcam_vmic'
# Root-enumerated MEDIA devices get instance IDs like ROOT\MEDIA\0000, so the
# device(s) are located by hardware ID; this is only a legacy fallback.
$fallbackInstanceId = 'ROOT\PHONE_AS_WEBCAM_VMIC'
# Fixed path: must match the kernel driver's \??\C:\ProgramData\... path.
$ipcParent = 'C:\ProgramData\phone-as-webcam'
$ipcDir = Join-Path $ipcParent 'audio'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = ([Security.Principal.WindowsPrincipal]$identity).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
$allowedOwners = @(
    'S-1-5-18',
    'S-1-5-32-544',
    'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
)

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

function Remove-ManagedPath([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        return
    }
    $attr = [System.IO.File]::GetAttributes($Path)
    if (($attr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        # Remove only the link/junction itself, never its target contents.
        if (($attr -band [System.IO.FileAttributes]::Directory) -ne 0) {
            [System.IO.Directory]::Delete($Path, $false)
        } else {
            [System.IO.File]::Delete($Path)
        }
        return
    }
    if (($attr -band [System.IO.FileAttributes]::Directory) -eq 0) {
        Remove-Item -LiteralPath $Path -Force
        return
    }
    $ownerSid = (Get-Acl -LiteralPath $Path).GetOwner(
        [System.Security.Principal.SecurityIdentifier]).Value
    if ($ownerSid -notin $allowedOwners) {
        throw "Refusing to recursively delete '$Path': owned by untrusted SID $ownerSid."
    }
    foreach ($child in @(Get-ChildItem -LiteralPath $Path -Force)) {
        Remove-ManagedPath -Path $child.FullName
    }
    [System.IO.Directory]::Delete($Path, $false)
}

function Get-PawInstanceIds {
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

function Get-PublishedDriverNames {
    # Prefer the DISM PowerShell cmdlet (property names are locale-independent).
    try {
        $drivers = @(Get-WindowsDriver -Online -ErrorAction Stop)
        $names = @()
        foreach ($driver in $drivers) {
            $original = [string]$driver.OriginalFileName
            if ($original -and ((Split-Path -Leaf $original) -ieq $infName)) {
                if ($driver.Driver -match '^oem\d+\.inf\z') {
                    $names += $driver.Driver
                }
            }
        }
        return $names
    } catch {
        # fall through to pnputil parsing below
    }
    $names = @()
    try {
        $out = Invoke-Native -FilePath 'pnputil.exe' -Arguments @('/enum-drivers') -What 'pnputil enum-drivers'
    } catch {
        return $names
    }
    # pnputil output is localized; only fall back to the English field names
    # and warn if the package cannot be identified from the output.
    $blocks = ($out -split "`r?`n\s*`r?`n")
    foreach ($block in $blocks) {
        if ($block -match [regex]::Escape($infName)) {
            if ($block -match 'Published Name:\s*(oem\d+\.inf)') {
                $names += $Matches[1]
            }
        }
    }
    return $names
}

try {
    if (-not $isAdmin) {
        throw 'Administrator rights are required. Open an elevated PowerShell (Run as administrator) and re-run uninstall.ps1.'
    }

    # --- Remove the device node(s) ---------------------------------------------
    $instanceIds = @(Get-PawInstanceIds)
    if ($instanceIds.Count -gt 0) {
        foreach ($instanceId in $instanceIds) {
            Write-Output "Removing device $instanceId..."
            $out = Invoke-Native -FilePath 'pnputil.exe' -Arguments @('/remove-device', $instanceId) `
                -What "pnputil remove-device $instanceId" -OkCodes @(0, 259, 3010)
            if ($out.Trim()) {
                Write-Output $out.Trim()
            }
        }
    } else {
        Write-Output "No device with hardware ID $hardwareId is present."
    }

    # --- Delete staged driver package(s) --------------------------------------
    $published = @(Get-PublishedDriverNames)
    if ($published.Count -eq 0) {
        Write-Warning ("No staged driver package matching $infName was found (or it could not be identified). " +
            "If the package is still listed in 'pnputil /enum-drivers', delete it manually: " +
            'pnputil /delete-driver oemNN.inf /uninstall /force')
    } else {
        foreach ($oem in $published) {
            Write-Output "Deleting driver package $oem..."
            $out = Invoke-Native -FilePath 'pnputil.exe' -Arguments @('/delete-driver', $oem, '/uninstall', '/force') `
                -What "pnputil delete-driver $oem" -OkCodes @(0, 259, 3010)
            if ($out.Trim()) {
                Write-Output $out.Trim()
            }
        }
    }

    # --- Remove the audio SHM directory (never follow reparse points) ---------
    if (-not $KeepAudioDirectory) {
        if (Test-Path -LiteralPath $ipcParent) {
            $parentAttr = [System.IO.File]::GetAttributes($ipcParent)
            if (($parentAttr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw ("Refusing to clean '$ipcParent': it is a reparse point (junction/symlink). " +
                    'Inspect and remove it manually, then delete the audio directory by hand.')
            }
            if (($parentAttr -band [System.IO.FileAttributes]::Directory) -eq 0) {
                throw "'$ipcParent' exists but is not a directory; refusing to continue cleanup."
            }
            $parentOwner = (Get-Acl -LiteralPath $ipcParent).GetOwner(
                [System.Security.Principal.SecurityIdentifier]).Value
            if ($parentOwner -notin $allowedOwners) {
                throw "Refusing to clean '$ipcDir' under '$ipcParent': owned by untrusted SID $parentOwner."
            }
            Remove-ManagedPath -Path $ipcDir
            $remaining = @(Get-ChildItem -LiteralPath $ipcParent -Force -ErrorAction SilentlyContinue)
            if ($remaining.Count -eq 0) {
                [System.IO.Directory]::Delete($ipcParent, $false)
                Write-Output "Removed $ipcDir and empty $ipcParent."
            } else {
                Write-Output "Removed $ipcDir; kept $ipcParent because it still contains other items (e.g. shm)."
            }
        } else {
            Write-Output "$ipcDir is not present."
        }
    } else {
        Write-Output "Kept $ipcDir (-KeepAudioDirectory)."
    }

    Write-Output ''
    Write-Output 'Uninstall complete.'
    Write-Output 'Manual follow-ups if you used test-signing:'
    Write-Output '  - Remove the test certificate from LocalMachine\Root and LocalMachine\TrustedPublisher'
    Write-Output '    (certlm.msc) if you no longer need it.'
    Write-Output '  - Elevated: bcdedit /set testsigning off  (then reboot) to restore normal driver enforcement.'
    Write-Output '  - A reboot is recommended so the audio endpoint list refreshes.'
    exit 0
} catch {
    Write-Error $_
    exit 1
}
