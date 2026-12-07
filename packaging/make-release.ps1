<#
.SYNOPSIS
  Build Efficiency Bar and package it as dist\EfficiencyBar-<version>-x64.zip.

.DESCRIPTION
  The zip holds island.exe, the package manifest and logos, install.ps1,
  uninstall.ps1, README.md and LICENSE. Attach it to a GitHub release.

.PARAMETER TargetDir
  Cargo target folder to build into (default: target).
#>
param([string]$TargetDir = 'target')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    $env:CARGO_TARGET_DIR = $TargetDir
    # cargo reports progress on stderr; don't let that count as an error.
    $ErrorActionPreference = 'Continue'
    cargo build --release
    $ErrorActionPreference = 'Stop'
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

    $name = "EfficiencyBar-$version-x64"
    $out = Join-Path $root "dist\$name"
    if (Test-Path $out) { Remove-Item $out -Recurse -Force }
    New-Item -ItemType Directory -Force (Join-Path $out 'package') | Out-Null

    Copy-Item (Join-Path $TargetDir 'release\island.exe') $out
    Copy-Item packaging\AppxManifest.xml (Join-Path $out 'package')
    # Only the logos the package manifest uses (not the icon sources).
    New-Item -ItemType Directory -Force (Join-Path $out 'package\assets') | Out-Null
    Copy-Item packaging\assets\*Logo*.png (Join-Path $out 'package\assets')
    Copy-Item packaging\install.ps1, packaging\uninstall.ps1, README.md, LICENSE $out

    $zip = Join-Path $root "dist\$name.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    # Built entry by entry so folder paths use "/" (Windows PowerShell's
    # Compress-Archive writes "\", which some unzip tools mishandle).
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    try {
        foreach ($f in Get-ChildItem $out -Recurse -File) {
            $entry = $f.FullName.Substring($out.Length + 1).Replace('\', '/')
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $f.FullName, $entry, 'Optimal') | Out-Null
        }
    } finally { $archive.Dispose() }
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash
    "Built $zip"
    "SHA-256: $hash"
} finally {
    Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    Pop-Location
}
