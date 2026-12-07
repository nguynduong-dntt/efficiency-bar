# Make every icon Efficiency Bar needs from one square master PNG.
#
#   packaging\make-icons.ps1 [-Source path\to\icon.png]
#
# The master (default packaging\assets\icon.png) should be square, 1024x1024
# (512 at least), sRGB. Writes, next to it in packaging\assets:
#   app.ico                  the exe icon (16-256 px), embedded by build.rs
#   tray.ico                 the notification-area icon: just the pill
#   Square44x44Logo*.png, Square150x150Logo.png, StoreLogo.png   package logos
param([string]$Source = (Join-Path $PSScriptRoot "assets\icon.png"))
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot "assets"
$src = [System.Drawing.Image]::FromFile((Resolve-Path $Source))

# The pill inside the master, as fractions of its size (left, top, width,
# height, corner radius). Used for the tray, where the whole square would be
# too busy at 16 px. Update these if the design changes.
$pill = @(0.128, 0.360, 0.744, 0.279, 0.055)

function New-Square([int]$size, [bool]$pillOnly) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    if (-not $pillOnly) {
        $g.DrawImage($src, 0, 0, $size, $size)
    } else {
        # Scale so the pill spans the full width, centered vertically.
        $s = $size / ($pill[2] * $src.Width)
        $ox = -$pill[0] * $src.Width * $s
        $oy = ($size - $pill[3] * $src.Height * $s) / 2 - $pill[1] * $src.Height * $s
        $scaled = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $gs = [System.Drawing.Graphics]::FromImage($scaled)
        $gs.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $gs.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $gs.DrawImage($src, [single]$ox, [single]$oy, [single]($src.Width * $s), [single]($src.Height * $s))
        $gs.Dispose()
        $w = $size; $h = $pill[3] * $src.Height * $s; $y = ($size - $h) / 2
        $r = [Math]::Min($pill[4] * $src.Width * $s, $h / 2); $d = 2 * $r
        $path = New-Object System.Drawing.Drawing2D.GraphicsPath
        $path.AddArc(0, $y, $d, $d, 180, 90); $path.AddArc($w - $d, $y, $d, $d, 270, 90)
        $path.AddArc($w - $d, $y + $h - $d, $d, $d, 0, 90); $path.AddArc(0, $y + $h - $d, $d, $d, 90, 90)
        $path.CloseFigure()
        $brush = New-Object System.Drawing.TextureBrush $scaled
        $g.FillPath($brush, $path)
        # A thin dark edge so the white pill still shows on a light taskbar.
        $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(200, 20, 20, 20)), ([Math]::Max(1.0, $size / 24))
        $g.DrawPath($pen, $path)
        $brush.Dispose(); $pen.Dispose(); $scaled.Dispose()
    }
    $g.Dispose()
    $bmp
}

function Save-Png([System.Drawing.Bitmap]$bmp, [string]$file) {
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
}

# An .ico made of PNG images (supported since Windows Vista).
function Save-Ico([int[]]$sizes, [bool]$pillOnly, [string]$file) {
    $pngs = foreach ($s in $sizes) {
        $b = New-Square $s $pillOnly; $ms = New-Object System.IO.MemoryStream
        $b.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); $b.Dispose(); , $ms.ToArray()
    }
    $out = New-Object System.IO.MemoryStream; $w = New-Object System.IO.BinaryWriter $out
    $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $s = $sizes[$i]; $dim = if ($s -ge 256) { 0 } else { $s }
        $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
        $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$offset)
        $offset += $pngs[$i].Length
    }
    foreach ($p in $pngs) { $w.Write($p) }
    [System.IO.File]::WriteAllBytes($file, $out.ToArray())
}

Save-Ico @(16, 20, 24, 32, 40, 48, 64, 256) $false (Join-Path $assets "app.ico")
Save-Ico @(16, 20, 24, 32, 40, 48, 64) $true (Join-Path $assets "tray.ico")
foreach ($l in @(@("Square44x44Logo.png", 44), @("Square150x150Logo.png", 150), @("StoreLogo.png", 50))) {
    $b = New-Square $l[1] $false; Save-Png $b (Join-Path $assets $l[0]); $b.Dispose()
}
# Exact sizes for the taskbar, Start and Alt+Tab, drawn without a tile plate.
foreach ($s in 16, 24, 32, 48, 256) {
    $b = New-Square $s $false
    Save-Png $b (Join-Path $assets "Square44x44Logo.targetsize-$($s)_altform-unplated.png")
    Save-Png $b (Join-Path $assets "Square44x44Logo.targetsize-$s.png"); $b.Dispose()
}
$src.Dispose()
"icons written to $assets"
