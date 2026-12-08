<#
.SYNOPSIS
  Download the latest Efficiency Bar release from GitHub and install it.

.DESCRIPTION
  For a one-line install from PowerShell:

    irm https://raw.githubusercontent.com/nguynduong-dntt/efficiency-bar/main/packaging/get.ps1 | iex

  Fetches the newest release's zip, checks it against the SHA-256 digest
  GitHub lists for it, extracts it to a temporary folder and runs its
  install.ps1 (which copies Efficiency Bar to %LOCALAPPDATA%\Programs and
  starts it). Files fetched this way aren't marked as downloaded from the
  internet, so Windows doesn't show the SmartScreen prompt it shows for the
  unsigned exe in a zip downloaded with a browser.
#>
# Run in its own scope so nothing leaks into the session that piped it to iex.
& {
    $ErrorActionPreference = 'Stop'
    $repo = 'nguynduong-dntt/efficiency-bar'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

    Write-Host "Finding the latest Efficiency Bar release..."
    $release = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'efficiency-bar-installer' }
    $asset = $release.assets | Where-Object { $_.name -like 'EfficiencyBar-*-x64.zip' } | Select-Object -First 1
    if (-not $asset) { throw "No EfficiencyBar-*-x64.zip in release $($release.tag_name)." }

    $work = Join-Path $env:TEMP ("EfficiencyBar-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force $work | Out-Null
    try {
        $zip = Join-Path $work $asset.name
        Write-Host "Downloading $($asset.name) ($([math]::Round($asset.size / 1MB, 2)) MB)..."
        Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing

        # GitHub records each upload's SHA-256; refuse a zip that doesn't match.
        if ($asset.digest -match '^sha256:([0-9a-f]{64})$') {
            $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
            if ($actual -ne $Matches[1]) { throw "Checksum mismatch for $($asset.name): got $actual, expected $($Matches[1])." }
            Write-Host "Checksum OK."
        } else {
            Write-Host "GitHub listed no checksum for this file; skipping the check."
        }

        $dir = Join-Path $work 'files'
        Expand-Archive $zip -DestinationPath $dir
        # A child PowerShell, so the default execution policy doesn't block the
        # script file (piping into iex only covers this script's own text).
        powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $dir 'install.ps1')
        if ($LASTEXITCODE) { throw "install.ps1 failed (exit code $LASTEXITCODE)." }
    } finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}
