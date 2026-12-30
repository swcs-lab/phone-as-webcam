param(
    [switch]$ComOnly
)

$ErrorActionPreference = 'Stop'
$registrarName = 'phone-as-webcam-vcam-mf.exe'
$programFiles = if (-not [string]::IsNullOrWhiteSpace($env:ProgramW6432)) {
    $env:ProgramW6432
} else {
    $env:ProgramFiles
}
$installDir = Join-Path $programFiles 'phone-as-webcam'
$ipcParent = Join-Path $env:ProgramData 'phone-as-webcam'
$ipcDir = Join-Path $ipcParent 'shm'
$comClsidKey = 'HKLM\Software\Classes\CLSID\{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}'
$comClsidPsPath = 'Registry::HKEY_LOCAL_MACHINE\Software\Classes\CLSID\{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = ([Security.Principal.WindowsPrincipal]$identity).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
$allowedOwners = @(
    'S-1-5-18',
    'S-1-5-32-544',
    'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
)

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

# Returns the installed registrar path only when the install directory and
# registrar are regular (non-reparse) objects in an admin/system-owned folder.
# Used before ANY execution of the installed registrar, elevated or not.
function Get-SafeRegistrar {
    if (-not (Test-Path -LiteralPath $installDir)) {
        return $null
    }
    $dirAttr = [System.IO.File]::GetAttributes($installDir)
    if (($dirAttr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0 -or
        ($dirAttr -band [System.IO.FileAttributes]::Directory) -eq 0) {
        return $null
    }
    $dirOwner = (Get-Acl -LiteralPath $installDir).GetOwner(
        [System.Security.Principal.SecurityIdentifier]).Value
    if ($dirOwner -notin $allowedOwners) {
        return $null
    }
    $registrar = Join-Path $installDir $registrarName
    if (-not (Test-Path -LiteralPath $registrar)) {
        return $null
    }
    $regAttr = [System.IO.File]::GetAttributes($registrar)
    if (($regAttr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0 -or
        ($regAttr -band [System.IO.FileAttributes]::Directory) -ne 0) {
        return $null
    }
    return $registrar
}

function Remove-ComRegistryKey {
    if (-not (Test-Path -LiteralPath $comClsidPsPath)) {
        return
    }
    # Windows PowerShell 5.1 turns native stderr into a terminating error when
    # $ErrorActionPreference is Stop; temporarily relax it around reg.exe.
    $previous = $ErrorActionPreference
    $code = 0
    $ErrorActionPreference = 'Continue'
    try {
        & reg.exe delete $comClsidKey /f 2>&1 | Out-Null
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if ((Test-Path -LiteralPath $comClsidPsPath) -or ($code -ne 0 -and $code -ne 1)) {
        throw "Failed to remove COM registry key (reg.exe exit $code)."
    }
}

function Invoke-ElevatedCleanup {
    if (-not $isAdmin) {
        throw 'Administrator rights are required for the COM cleanup step.'
    }

    $registrar = Get-SafeRegistrar
    $ranRegistrar = $false
    if ($registrar) {
        & $registrar unregister-com
        if ($LASTEXITCODE -ne 0) {
            throw "unregister-com failed with exit code $LASTEXITCODE"
        }
        $ranRegistrar = $true
    }
    if (-not $ranRegistrar) {
        Remove-ComRegistryKey
    }

    # Validate the IPC parent BEFORE touching the shm child: if the parent is
    # a junction/symlink planted under writable C:\ProgramData, remove only the
    # link itself and never recurse through it into its target.
    if (Test-Path -LiteralPath $ipcParent) {
        $parentAttr = [System.IO.File]::GetAttributes($ipcParent)
        if (($parentAttr -band [System.IO.FileAttributes]::ReparsePoint) -ne 0 -or
            ($parentAttr -band [System.IO.FileAttributes]::Directory) -eq 0) {
            Remove-ManagedPath -Path $ipcParent
        } else {
            $parentOwner = (Get-Acl -LiteralPath $ipcParent).GetOwner(
                [System.Security.Principal.SecurityIdentifier]).Value
            if ($parentOwner -notin $allowedOwners) {
                throw "Refusing to clean IPC directory under '$ipcParent': owned by untrusted SID $parentOwner."
            }
            Remove-ManagedPath -Path $ipcDir
            $remaining = @(Get-ChildItem -LiteralPath $ipcParent -Force -ErrorAction SilentlyContinue)
            if ($remaining.Count -eq 0) {
                $parentAttrAfter = [System.IO.File]::GetAttributes($ipcParent)
                if (($parentAttrAfter -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                    Remove-ManagedPath -Path $ipcParent
                } else {
                    [System.IO.Directory]::Delete($ipcParent, $false)
                }
            }
        }
    }
    Remove-ManagedPath -Path $installDir
}

try {
    if ($ComOnly) {
        Invoke-ElevatedCleanup
        exit 0
    }

    $registrar = Get-SafeRegistrar
    if ($registrar) {
        & $registrar unregister-camera
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "unregister-camera returned exit code $LASTEXITCODE"
        }
    } else {
        Write-Warning 'Installed registrar missing or install path not trusted; skipping per-user camera removal step.'
    }

    if ($isAdmin) {
        Invoke-ElevatedCleanup
    } else {
        Write-Output 'Requesting administrator approval for COM/IPC cleanup (UAC prompt)...'
        $proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-ComOnly'
        )
        if ($proc.ExitCode -ne 0) {
            throw "Elevated COM cleanup failed with exit code $($proc.ExitCode)"
        }
    }
    Write-Output 'Unregistered phone-as-webcam Media Foundation virtual camera.'
    exit 0
} catch {
    Write-Error $_
    exit 1
}
