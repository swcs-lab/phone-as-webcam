#!/usr/bin/env pwsh
<#
.SYNOPSIS
    Run the phone-as-webcam Rust workspace checks from the repository root.

.DESCRIPTION
    Runs cargo fmt --all -- --check, cargo test --workspace and
    cargo clippy --workspace --all-targets -- -D warnings, stopping on the first
    failure. Android, virtual-camera and brand checks are described in
    .agents/workflows/verify.md and are not run here.
#>
[CmdletBinding()]
param(
    [switch]$SkipFormat,
    [switch]$SkipTests,
    [switch]$SkipClippy
)

$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $repo

if (-not $SkipFormat) {
    Write-Host '==> cargo fmt --all -- --check'
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

if (-not $SkipTests) {
    Write-Host '==> cargo test --workspace'
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

if (-not $SkipClippy) {
    Write-Host '==> cargo clippy --workspace --all-targets -- -D warnings'
    cargo clippy --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host 'All requested checks passed.'
