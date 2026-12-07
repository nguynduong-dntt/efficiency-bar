<#
.SYNOPSIS
  Remove Island installed by install.ps1.

.DESCRIPTION
  Closes Island, removes its package registration, Start menu shortcut,
  "Start with Windows" entry and program files. Your settings in
  %APPDATA%\island are kept unless you pass -RemoveSettings.

.PARAMETER Destination
  Where Island was installed. Default: %LOCALAPPDATA%\Programs\Island.
.PARAMETER RemoveSettings
  Also delete %APPDATA%\island (settings, alarms and the log).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Island\uninstall.ps1"
#>
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\Island'),
    [switch]$RemoveSettings
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $Destination 'island.exe'

# Close Island if it's running from here.
Get-Process island -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ($_.Path -ieq $exe) } |
    ForEach-Object { $_.CloseMainWindow() | Out-Null; Start-Sleep -Milliseconds 800; if (-not $_.HasExited) { $_ | Stop-Process -Force } }

# The package registration, only if it belongs to this install.
$pkg = Get-AppxPackage -Name 'Island.DynamicIsland'
if ($pkg -and $pkg.InstallLocation -and $pkg.InstallLocation.StartsWith($Destination, [StringComparison]::OrdinalIgnoreCase)) {
    Remove-AppxPackage $pkg.PackageFullName
    "Removed the notifications package"
}

# "Start with Windows", only if it points here.
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$cmd = (Get-ItemProperty $run -Name Island -ErrorAction SilentlyContinue).Island
if ($cmd -and $cmd.Trim('"') -ieq $exe) {
    Remove-ItemProperty $run -Name Island
    "Removed Start with Windows"
}

$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Island.lnk'
if (Test-Path $lnk) { Remove-Item $lnk -Force; "Removed the Start menu shortcut" }

if (Test-Path $Destination) {
    Remove-Item $Destination -Recurse -Force
    "Removed $Destination"
}

$settings = Join-Path $env:APPDATA 'island'
if ($RemoveSettings) {
    if (Test-Path $settings) { Remove-Item $settings -Recurse -Force; "Removed your settings ($settings)" }
} elseif (Test-Path $settings) {
    "Kept your settings in $settings (run with -RemoveSettings to delete them)"
}
"Island is uninstalled."
