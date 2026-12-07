<#
.SYNOPSIS
  Remove Efficiency Bar installed by install.ps1.

.DESCRIPTION
  Closes Efficiency Bar, removes its package registration, Start menu shortcut,
  "Start with Windows" entry and program files. Your settings in
  %APPDATA%\island are kept unless you pass -RemoveSettings.

.PARAMETER Destination
  Where Efficiency Bar was installed. Default: %LOCALAPPDATA%\Programs\Efficiency Bar.
.PARAMETER RemoveSettings
  Also delete %APPDATA%\island (settings, alarms and the log).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Efficiency Bar\uninstall.ps1"
#>
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\Efficiency Bar'),
    [switch]$RemoveSettings
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $Destination 'island.exe'

# Close Efficiency Bar if it's running from here.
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
# (Named "Island" before the app was renamed.)
foreach ($name in 'Efficiency Bar', 'Island') {
    $cmd = (Get-ItemProperty $run -Name $name -ErrorAction SilentlyContinue).$name
    if ($cmd -and $cmd.Trim('"') -ieq $exe) {
        Remove-ItemProperty $run -Name $name
        "Removed Start with Windows"
    }
}

foreach ($n in 'Efficiency Bar.lnk', 'Island.lnk') {
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) $n
    if (Test-Path $lnk) { Remove-Item $lnk -Force; "Removed the Start menu shortcut" }
}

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
"Efficiency Bar is uninstalled."
