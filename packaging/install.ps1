<#
.SYNOPSIS
  Install Efficiency Bar for the current user (no admin rights needed).

.DESCRIPTION
  Run from the extracted release folder. Copies Efficiency Bar to
  %LOCALAPPDATA%\Programs\Efficiency Bar, adds a Start menu shortcut, registers the
  package identity Efficiency Bar needs to read notifications (only possible with
  Developer Mode on), and starts it. Running it again updates Efficiency Bar in
  place; your settings in %APPDATA%\island are kept.

.PARAMETER Destination
  Where to install. Default: %LOCALAPPDATA%\Programs\Efficiency Bar.
.PARAMETER SkipNotifications
  Don't register the package identity (notifications stay off).
.PARAMETER NoLaunch
  Don't start Efficiency Bar afterwards.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\install.ps1
#>
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\Efficiency Bar'),
    [switch]$SkipNotifications,
    [switch]$NoLaunch
)
$ErrorActionPreference = 'Stop'
$src = $PSScriptRoot
$packageName = 'Island.DynamicIsland'

if (-not (Test-Path (Join-Path $src 'island.exe'))) {
    throw "island.exe not found next to install.ps1. Run this from the extracted release folder."
}

# Close a running copy from the install folder, so its files can be replaced.
$exe = Join-Path $Destination 'island.exe'
Get-Process island -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ($_.Path -ieq $exe) } |
    ForEach-Object { "Closing the running Efficiency Bar..."; $_.CloseMainWindow() | Out-Null; Start-Sleep -Milliseconds 800; if (-not $_.HasExited) { $_ | Stop-Process -Force } }

# Copy the files.
New-Item -ItemType Directory -Force $Destination | Out-Null
Copy-Item (Join-Path $src 'island.exe') $Destination -Force
foreach ($f in 'uninstall.ps1', 'README.md', 'LICENSE') {
    if (Test-Path (Join-Path $src $f)) { Copy-Item (Join-Path $src $f) $Destination -Force }
}
$pkgDir = Join-Path $Destination 'package'
if (Test-Path $pkgDir) { Remove-Item $pkgDir -Recurse -Force }
Copy-Item (Join-Path $src 'package') $pkgDir -Recurse
# Files from a downloaded zip are marked as "from the internet"; clear that.
Get-ChildItem $Destination -Recurse -File | Unblock-File
"Installed to $Destination"

# Start menu shortcut (replacing one from before the app was renamed).
$old = Join-Path ([Environment]::GetFolderPath('Programs')) 'Island.lnk'
if (Test-Path $old) { Remove-Item $old -Force }
$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Efficiency Bar.lnk'
$shell = New-Object -ComObject WScript.Shell
$s = $shell.CreateShortcut($lnk)
$s.TargetPath = $exe
$s.WorkingDirectory = $Destination
$s.Description = 'Efficiency Bar'
$s.Save()
"Added Efficiency Bar to the Start menu"

# Package identity, for notifications.
if ($SkipNotifications) {
    "Skipped notifications setup (-SkipNotifications)."
} else {
    $devMode = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock' -ErrorAction SilentlyContinue).AllowDevelopmentWithoutDevLicense
    if ($devMode -ne 1) {
        ""
        "Notifications are off: they need Developer Mode in this preview."
        "To turn them on: Settings > System > For developers > Developer Mode, then run install.ps1 again."
        ""
    } else {
        $existing = Get-AppxPackage -Name $packageName
        if ($existing) { Remove-AppxPackage $existing.PackageFullName }
        Add-AppxPackage -Register (Join-Path $pkgDir 'AppxManifest.xml') -ExternalLocation $Destination
        "Notifications set up. The first time Efficiency Bar starts, Windows asks to allow notification access: choose Allow."
    }
}

if (-not $NoLaunch) {
    Start-Process $exe -WorkingDirectory $Destination
    "Efficiency Bar is running. Right-click its tray icon for Settings."
}
