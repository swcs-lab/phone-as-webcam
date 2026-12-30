param(
    [switch]$ComOnly,
    [string]$UserSid = ''
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$binDir = Join-Path $root 'build\bin'
$registrarName = 'phone-as-webcam-vcam-mf.exe'
$dllName = 'phone_as_webcam_mf_vcam.dll'
$readerName = 'mf-vcam-reader.exe'
# The virtual-camera DLL is x64 and always belongs in the 64-bit Program Files
# directory. Prefer ProgramW6432 so the script behaves the same from a 32-bit
# PowerShell process (where $env:ProgramFiles points at Program Files (x86)).
$programFiles = if (-not [string]::IsNullOrWhiteSpace($env:ProgramW6432)) {
    $env:ProgramW6432
} else {
    $env:ProgramFiles
}
$installDir = Join-Path $programFiles 'phone-as-webcam'
$ipcParent = Join-Path $env:ProgramData 'phone-as-webcam'
$ipcDir = Join-Path $ipcParent 'shm'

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
        # New directories created by the elevated process are owned by
        # BUILTIN\Administrators; verify that before trusting/reusing it.
        $ownerSid = (Get-Acl -LiteralPath $Path).GetOwner(
            [System.Security.Principal.SecurityIdentifier]).Value
        if ($ownerSid -notin $allowedOwners) {
            throw "New directory '$Path' has unexpected owner SID $ownerSid."
        }
    }
    Set-ExplicitDirectoryAcl -Path $Path -Rules $Rules
}

function Invoke-ElevatedComSetup {
    if (-not $isAdmin) {
        throw 'Administrator rights are required for the COM/IPC setup step.'
    }
    if ($UserSid) {
        if ($UserSid -notmatch '^S-1-\d+(-\d+)+\z') {
            throw 'Invalid interactive user SID.'
        }
        $targetSid = $UserSid
    } else {
        $targetSid = $currentSid
    }
    foreach ($name in @($registrarName, $dllName)) {
        $src = Join-Path $binDir $name
        if (-not (Test-Path -LiteralPath $src)) {
            throw "Build output missing: $src. Run build.ps1 first."
        }
    }

    $installRules = @(
        @{ Sid = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-545'; Rights = 'ReadAndExecute' },
        @{ Sid = 'S-1-5-19'; Rights = 'ReadAndExecute' },
        @{ Sid = $targetSid; Rights = 'ReadAndExecute' }
    )
    $parentRules = @(
        @{ Sid = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-19'; Rights = 'ReadAndExecute' },
        @{ Sid = $targetSid; Rights = 'ReadAndExecute' }
    )
    $shmRules = @(
        @{ Sid = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Sid = 'S-1-5-19'; Rights = 'Modify' },
        @{ Sid = $targetSid; Rights = 'Modify' }
    )

    # Install location readable by LOCAL SERVICE (FrameServer) and the target
    # user, writable only by SYSTEM/Administrators.
    Initialize-ManagedDirectory -Path $installDir -Rules $installRules
    foreach ($name in @($registrarName, $dllName, $readerName)) {
        $src = Join-Path $binDir $name
        if (-not (Test-Path -LiteralPath $src)) {
            continue
        }
        $dst = Join-Path $installDir $name
        if (Test-Path -LiteralPath $dst) {
            # FrameServer may have the old DLL loaded; a loaded DLL can be
            # renamed but not overwritten. Keep the old file under a unique
            # backup name so this update works without stopping FrameServer
            # (the new DLL takes effect on the next FrameServer start/reboot).
            $backup = "$dst.old." + [DateTime]::UtcNow.Ticks
            try {
                Move-Item -LiteralPath $dst -Destination $backup -Force
            } catch {
                throw "Cannot replace '$dst' while it is in use: $($_.Exception.Message). Close camera apps or reboot and re-run register.ps1."
            }
        }
        Copy-Item -LiteralPath $src -Destination $dst -Force
    }

    # Machine-wide IPC directory: backing/pointer files and lock files for the
    # FrameServer media source. Parent is traverse/read-only for user/LS.
    Initialize-ManagedDirectory -Path $ipcParent -Rules $parentRules
    Initialize-ManagedDirectory -Path $ipcDir -Rules $shmRules

    & (Join-Path $installDir $registrarName) register-com (Join-Path $installDir $dllName)
    if ($LASTEXITCODE -ne 0) {
        throw "register-com failed with exit code $LASTEXITCODE"
    }
}

try {
    if ($ComOnly) {
        Invoke-ElevatedComSetup
        exit 0
    }

    if ($isAdmin) {
        Invoke-ElevatedComSetup
    } else {
        if ($currentSid -notmatch '^S-1-\d+(-\d+)+\z') {
            throw 'Unable to determine the interactive user SID.'
        }
        Write-Output 'Requesting administrator approval for COM/IPC setup (UAC prompt)...'
        $proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
            '-ComOnly', '-UserSid', $currentSid
        )
        if ($proc.ExitCode -ne 0) {
            throw "Elevated COM setup failed with exit code $($proc.ExitCode)"
        }
    }

    # Per-user virtual camera registration must run as the interactive user.
    $registrar = Join-Path $installDir $registrarName
    if (-not (Test-Path -LiteralPath $registrar)) {
        throw "Installed registrar not found: $registrar"
    }
    & $registrar register-camera
    if ($LASTEXITCODE -ne 0) {
        throw "register-camera failed with exit code $LASTEXITCODE"
    }
    & $registrar status
    exit $LASTEXITCODE
} catch {
    Write-Error $_
    exit 1
}
