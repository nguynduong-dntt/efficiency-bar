<#
.SYNOPSIS
  Register (or remove) Efficiency Bar's sparse package so it can read notifications.

.DESCRIPTION
  Links target\release\island.exe to the package identity in AppxManifest.xml.
  Nothing is copied or installed system-wide; it's a per-user registration you
  can remove at any time with -Unregister.

  Requires Developer Mode (Settings > System > For developers), because the
  package is registered unsigned.

.EXAMPLE
  cargo build --release; .\packaging\register.ps1
.EXAMPLE
  .\packaging\register.ps1 -Unregister
#>
param([switch]$Unregister)
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$exeDir = Join-Path (Split-Path $here -Parent) 'target\release'
$existing = Get-AppxPackage -Name 'Island.DynamicIsland'

if ($Unregister) {
    if ($existing) { Remove-AppxPackage $existing.PackageFullName; 'Efficiency Bar package removed.' }
    else { 'Efficiency Bar package is not registered.' }
    return
}

$devMode = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock' -ErrorAction SilentlyContinue).AllowDevelopmentWithoutDevLicense
if ($devMode -ne 1) {
    throw 'Developer Mode is off. Turn it on in Settings > System > For developers, then run this again.'
}
if (-not (Test-Path (Join-Path $exeDir 'island.exe'))) {
    throw 'island.exe not found. Build it first: cargo build --release'
}

if ($existing) { Remove-AppxPackage $existing.PackageFullName }
Add-AppxPackage -Register (Join-Path $here 'AppxManifest.xml') -ExternalLocation $exeDir
'Registered. Start Efficiency Bar with: cargo run --release'
'The first time, Windows asks whether Efficiency Bar may access your notifications.'
