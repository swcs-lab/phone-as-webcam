<#
.SYNOPSIS
    Rename the standard VB-CABLE endpoints to the P.A.W. microphone names.

.DESCRIPTION
    This automates the same supported Windows endpoint friendly-name rename a
    user can perform in the Sound control panel. It only touches endpoints that
    belong to the VB-Audio Virtual Cable adapter and still have the exact
    baseline names CABLE Input / CABLE Output (or already have our renamed
    names). Custom or third-party endpoint names are left untouched.

    A backup of the original endpoint property values is written to
    ProgramData before changing anything, and -Restore puts them back only when
    the current values still match the names this script applied.

    Registry changes are an unsupported automation detail and can be reset by a
    driver reinstall or update. Run the helper again (or the installer repair
    action) after reinstalling VB-CABLE.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [switch]$Restore,
    [switch]$NoServiceRestart,
    [switch]$RestartAudioService,
    [switch]$Elevate,
    [string]$BackupPath = (Join-Path $env:ProgramData 'phone-as-webcam\audio-endpoint-backup.json'),
    [string]$Root = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio'
)

$ErrorActionPreference = 'Stop'

$NewPlaybackName = 'phone as webcam playback'
$NewCaptureName = 'phone as webcam microphone'
$BaselinePlaybackName = 'CABLE Input'
$BaselineCaptureName = 'CABLE Output'
$VendorAdapterName = 'VB-Audio Virtual Cable'

# MMDevices endpoint Properties values. Match what the Sound control panel
# writes for an endpoint friendly name; both are stored so every consumer
# (cpal reads FriendlyName first, DeviceDesc as fallback) sees the new name.
$DeviceDescKey = '{a45c254e-df1c-4efd-8020-67d146a850e0},2'
$FriendlyNameKey = '{a45c254e-df1c-4efd-8020-67d146a850e0},14'
$AdapterKey = '{b3f8fa53-0004-438e-9003-51a46e139bfc},6'
$InstanceKey = '{b3f8fa53-0004-438e-9003-51a46e139bfc},2'
$ManagedKeys = @($DeviceDescKey, $FriendlyNameKey)

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if ($Elevate -and -not $WhatIfPreference -and -not (Test-IsAdministrator)) {
    $argumentList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
    foreach ($switchName in @('Restore', 'NoServiceRestart', 'RestartAudioService')) {
        if (Get-Variable -Name $switchName -ValueOnly) {
            $argumentList += "-$switchName"
        }
    }
    if ($PSBoundParameters.ContainsKey('BackupPath')) {
        $argumentList += @('-BackupPath', "`"$BackupPath`"")
    }
    if ($PSBoundParameters.ContainsKey('Root')) {
        $argumentList += @('-Root', "`"$Root`"")
    }
    try {
        $child = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $argumentList -Wait -PassThru
        exit $child.ExitCode
    } catch {
        Write-Error "Elevation was cancelled or failed: $($_.Exception.Message)"
        exit 1
    }
}

if (-not $WhatIfPreference -and -not (Test-IsAdministrator)) {
    Write-Error 'This script must run from an elevated PowerShell (Administrator), or pass -Elevate.'
    exit 1
}

function Get-PropertyValue {
    param($Properties, [string]$Name)
    $property = $Properties.PSObject.Properties[$Name]
    if ($null -eq $property) { return $null }
    return [string]$property.Value
}

function Read-EndpointProperties {
    param([string]$PropertiesPath)
    if (-not (Test-Path -LiteralPath $PropertiesPath)) { return $null }
    try {
        return Get-ItemProperty -LiteralPath $PropertiesPath -ErrorAction Stop
    } catch {
        return $null
    }
}

function Get-MmdevicesEndpoints {
    $result = @()
    foreach ($flow in @('Render', 'Capture')) {
        $flowRoot = Join-Path $Root $flow
        if (-not (Test-Path -LiteralPath $flowRoot)) { continue }
        foreach ($key in Get-ChildItem -LiteralPath $flowRoot -ErrorAction SilentlyContinue) {
            $propertiesPath = Join-Path $key.PSPath 'Properties'
            $properties = Read-EndpointProperties $propertiesPath
            if ($null -eq $properties) { continue }
            $adapter = Get-PropertyValue $properties $AdapterKey
            if ([string]::IsNullOrWhiteSpace($adapter)) { continue }
            if ($adapter -notlike "*$VendorAdapterName*") { continue }
            $desc = Get-PropertyValue $properties $DeviceDescKey
            $friendly = Get-PropertyValue $properties $FriendlyNameKey
            $display = if (-not [string]::IsNullOrWhiteSpace($friendly)) { $friendly } else { $desc }
            $result += [pscustomobject]@{
                Flow = $flow
                Guid = $key.PSChildName
                PropertiesPath = $propertiesPath
                Adapter = $adapter
                Instance = (Get-PropertyValue $properties $InstanceKey)
                DeviceDesc = $desc
                FriendlyName = $friendly
                DisplayName = $display
                Properties = $properties
            }
        }
    }
    return $result
}

function Read-Backup {
    if (-not (Test-Path -LiteralPath $BackupPath)) {
        return [pscustomobject]@{ Version = 1; Entries = @() }
    }
    try {
        $backup = Get-Content -LiteralPath $BackupPath -Raw | ConvertFrom-Json
    } catch {
        throw "Backup file '$BackupPath' is not valid JSON: $($_.Exception.Message)"
    }
    if ($null -eq $backup -or $backup.Version -ne 1) {
        throw "Backup file '$BackupPath' has an unsupported format."
    }
    if ($null -eq $backup.Entries) { $backup.Entries = @() }
    return $backup
}

function Save-Backup {
    param($Backup)
    $parent = Split-Path -Parent $BackupPath
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $entries = @($Backup.Entries)
    if ($entries.Count -eq 0) {
        if (Test-Path -LiteralPath $BackupPath) {
            Remove-Item -LiteralPath $BackupPath -Force
        }
        return
    }
    $json = [pscustomobject]@{ Version = 1; Entries = $entries } | ConvertTo-Json -Depth 8
    $temp = "$BackupPath.tmp"
    Set-Content -LiteralPath $temp -Value $json -Encoding UTF8
    Move-Item -LiteralPath $temp -Destination $BackupPath -Force
}

function Get-FlowNewName {
    param([string]$Flow)
    if ($Flow -eq 'Render') { return $NewPlaybackName }
    return $NewCaptureName
}

function Get-FlowBaselineName {
    param([string]$Flow)
    if ($Flow -eq 'Render') { return $BaselinePlaybackName }
    return $BaselineCaptureName
}

function Test-NameIs {
    param([string]$Actual, [string]$Expected)
    return ($null -ne $Actual) -and ($Actual.Trim() -ieq $Expected)
}

function Get-TargetGroups {
    $endpoints = @(Get-MmdevicesEndpoints)
    if ($endpoints.Count -eq 0) { return @() }

    $groups = @()
    foreach ($group in ($endpoints | Group-Object -Property Instance)) {
        if ([string]::IsNullOrWhiteSpace($group.Name)) { continue }
        $render = @($group.Group | Where-Object { $_.Flow -eq 'Render' })
        $capture = @($group.Group | Where-Object { $_.Flow -eq 'Capture' })
        if ($render.Count -eq 0 -or $capture.Count -eq 0) { continue }

        $renderOk = $false
        foreach ($endpoint in $render) {
            if ((Test-NameIs $endpoint.DisplayName $BaselinePlaybackName) -or
                (Test-NameIs $endpoint.DisplayName $NewPlaybackName)) {
                $renderOk = $true
            }
        }
        $captureOk = $false
        foreach ($endpoint in $capture) {
            if ((Test-NameIs $endpoint.DisplayName $BaselineCaptureName) -or
                (Test-NameIs $endpoint.DisplayName $NewCaptureName)) {
                $captureOk = $true
            }
        }
        if (-not $renderOk -or -not $captureOk) {
            Write-Warning "Skipping VB-Audio Virtual Cable instance '$($group.Name)' because its endpoint names are not the standard baseline/P.A.W. names."
            continue
        }
        $primaryRender = $render | Where-Object {
            (Test-NameIs $_.DisplayName $BaselinePlaybackName) -or
            (Test-NameIs $_.DisplayName $NewPlaybackName)
        } | Select-Object -First 1
        $primaryCapture = $capture | Where-Object {
            (Test-NameIs $_.DisplayName $BaselineCaptureName) -or
            (Test-NameIs $_.DisplayName $NewCaptureName)
        } | Select-Object -First 1
        if ($null -eq $primaryRender -or $null -eq $primaryCapture) { continue }
        $groups += [pscustomobject]@{
            Instance = $group.Name
            Render = $primaryRender
            Capture = $primaryCapture
        }
    }
    return $groups
}

function Remove-StaleBackupEntries {
    param($Backup)
    $entries = @($Backup.Entries)
    if ($entries.Count -eq 0) { return }
    $endpoints = @(Get-MmdevicesEndpoints)
    $kept = @($entries | Where-Object {
        $entry = $_
        $null -ne ($endpoints | Where-Object {
            $_.Flow -eq $entry.Flow -and $_.Guid -eq $entry.Guid
        } | Select-Object -First 1)
    })
    if ($kept.Count -ne $entries.Count) {
        $removed = $entries.Count - $kept.Count
        $noun = if ($removed -eq 1) { 'entry' } else { 'entries' }
        Write-Host "Pruned $removed stale endpoint backup $noun."
    }
    $Backup.Entries = $kept
}

function Add-BackupEntries {
    param($Backup, $Targets)
    $entries = @($Backup.Entries)
    foreach ($target in $Targets) {
        foreach ($endpoint in @($target.Render, $target.Capture)) {
            $already = $entries | Where-Object {
                $_.Flow -eq $endpoint.Flow -and $_.Guid -eq $endpoint.Guid
            }
            if ($null -ne $already) { continue }
            # Re-read the store immediately before backup so we capture the
            # exact values we are about to replace.
            $current = Read-EndpointProperties $endpoint.PropertiesPath
            $values = @{}
            foreach ($managedKey in $ManagedKeys) {
                $property = $current.PSObject.Properties[$managedKey]
                if ($null -eq $property) {
                    $values[$managedKey] = [pscustomobject]@{ Exists = $false; Value = $null }
                } else {
                    $values[$managedKey] = [pscustomobject]@{ Exists = $true; Value = [string]$property.Value }
                }
            }
            $entries += [pscustomobject]@{
                Flow = $endpoint.Flow
                Guid = $endpoint.Guid
                Values = $values
            }
        }
    }
    $Backup.Entries = $entries
}

function Invoke-RestartAudioService {
    if ($WhatIfPreference -or $NoServiceRestart) { return }
    if (-not $RestartAudioService) {
        Write-Host 'Endpoint names will refresh after a reboot or after restarting the Windows Audio service (Audiosrv). No audio service was restarted automatically.'
        return
    }
    try {
        Restart-Service -Name Audiosrv -Force -ErrorAction Stop
        Write-Host 'Restarted Windows Audio service to refresh endpoint names.'
    } catch {
        Write-Warning "Could not restart Windows Audio automatically ($($_.Exception.Message)). Reboot or restart the audio service to refresh endpoint names."
    }
}

function Invoke-Restore {
    $backup = Read-Backup
    $entries = @($backup.Entries)
    if ($entries.Count -eq 0) {
        Write-Host 'No P.A.W. endpoint-name backup entries found; nothing to restore.'
        return
    }
    $endpoints = @(Get-MmdevicesEndpoints)
    $remaining = @()
    $changed = $false
    foreach ($entry in $entries) {
        $endpoint = $endpoints | Where-Object {
            $_.Flow -eq $entry.Flow -and $_.Guid -eq $entry.Guid
        } | Select-Object -First 1
        if ($null -eq $endpoint) {
            Write-Host "Skipping removed endpoint $($entry.Flow) $($entry.Guid)."
            continue
        }
        $expected = Get-FlowNewName $entry.Flow
        if (-not ((Test-NameIs $endpoint.DeviceDesc $expected) -or (Test-NameIs $endpoint.FriendlyName $expected))) {
            Write-Host "Skipping $($entry.Flow) endpoint $($entry.Guid): current name was changed by something else."
            $remaining += $entry
            continue
        }
        foreach ($managedKey in $ManagedKeys) {
            $savedProperty = $entry.Values.PSObject.Properties[$managedKey]
            if ($null -eq $savedProperty) { continue }
            $saved = $savedProperty.Value
            if ($null -eq $saved) { continue }
            if ($WhatIfPreference) {
                $action = if ($saved.Exists) { "restore to '$($saved.Value)'" } else { 'remove P.A.W. override' }
                Write-Host "WhatIf: would $action for $($entry.Flow) endpoint $($entry.Guid) property $managedKey"
                continue
            }
            if ($saved.Exists) {
                New-ItemProperty -LiteralPath $endpoint.PropertiesPath -Name $managedKey -Value ([string]$saved.Value) -PropertyType String -Force | Out-Null
            } else {
                Remove-ItemProperty -LiteralPath $endpoint.PropertiesPath -Name $managedKey -ErrorAction SilentlyContinue
            }
            $changed = $true
        }
    }
    if (-not $WhatIfPreference) {
        $backup.Entries = $remaining
        Save-Backup $backup
    }
    if ($WhatIfPreference) {
        Write-Host 'WhatIf: no registry values, backup files or services were changed.'
    } elseif ($changed) {
        Write-Host 'Restored original VB-CABLE endpoint names.'
    }
    Invoke-RestartAudioService
}

function Invoke-Rename {
    $targets = @(Get-TargetGroups)
    if ($targets.Count -eq 0) {
        Write-Host 'No standard VB-CABLE endpoints (CABLE Input / CABLE Output) matched; nothing renamed.'
        return
    }

    foreach ($target in $targets) {
        Write-Host "Found VB-Audio Virtual Cable instance $($target.Instance):"
        Write-Host "  $($target.Render.DisplayName) -> $NewPlaybackName"
        Write-Host "  $($target.Capture.DisplayName) -> $NewCaptureName"
    }

    if ($WhatIfPreference) {
        Write-Host "WhatIf: would write endpoint names for $($targets.Count) VB-CABLE instance(s) and backup originals to $BackupPath."
        return
    }

    $backup = Read-Backup
    Remove-StaleBackupEntries $backup
    Add-BackupEntries $backup $targets
    Save-Backup $backup

    $changed = $false
    foreach ($target in $targets) {
        foreach ($pair in @(
            @{ Endpoint = $target.Render; NewName = $NewPlaybackName },
            @{ Endpoint = $target.Capture; NewName = $NewCaptureName }
        )) {
            $endpoint = $pair.Endpoint
            if ((Test-NameIs $endpoint.DeviceDesc $pair.NewName) -and
                (Test-NameIs $endpoint.FriendlyName $pair.NewName)) {
                Write-Host "Already renamed: $($endpoint.Flow) endpoint $($endpoint.Guid)."
                continue
            }
            New-ItemProperty -LiteralPath $endpoint.PropertiesPath -Name $DeviceDescKey -Value $pair.NewName -PropertyType String -Force | Out-Null
            New-ItemProperty -LiteralPath $endpoint.PropertiesPath -Name $FriendlyNameKey -Value $pair.NewName -PropertyType String -Force | Out-Null
            $changed = $true
            Write-Host "Renamed $($endpoint.Flow) endpoint $($endpoint.Guid) to '$($pair.NewName)'."
        }
    }
    if ($changed) {
        Write-Host "Saved original endpoint names to $BackupPath."
    }
    Invoke-RestartAudioService
}

try {
    if ($Restore) {
        Invoke-Restore
    } else {
        Invoke-Rename
    }
    exit 0
} catch {
    Write-Error $_.Exception.Message
    exit 1
}
