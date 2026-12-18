$ErrorActionPreference = "Stop"

$iconDirectory = Join-Path $PSScriptRoot "..\src-tauri\icons"
New-Item -ItemType Directory -Force -Path $iconDirectory | Out-Null

Add-Type -AssemblyName System.Drawing

$bitmap = New-Object System.Drawing.Bitmap(256, 256)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$graphics.Clear([System.Drawing.Color]::FromArgb(14, 23, 36))

$gold = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(212, 164, 91))
$dark = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(14, 23, 36))
$graphics.FillRectangle($gold, 18, 18, 220, 220)

$font = New-Object System.Drawing.Font("Segoe UI", 148, [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
$graphics.DrawString("E", $font, $dark, 62, 28)

$pngPath = Join-Path $iconDirectory "icon.png"
$icoPath = Join-Path $iconDirectory "icon.ico"
$bitmap.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)

$iconHandle = $bitmap.GetHicon()
$icon = [System.Drawing.Icon]::FromHandle($iconHandle)
$stream = [System.IO.File]::Create($icoPath)
try {
    $icon.Save($stream)
}
finally {
    $stream.Dispose()
    $icon.Dispose()
    [System.Runtime.InteropServices.Marshal]::DestroyIcon($iconHandle)
    $font.Dispose()
    $gold.Dispose()
    $dark.Dispose()
    $graphics.Dispose()
    $bitmap.Dispose()
}

Write-Host "Generated EVE Mate Windows icons in $iconDirectory"
