#Requires -Version 5.1
<#
.SYNOPSIS
    Generates the SIGNAL application/tray icon set for win-package-hub.

.DESCRIPTION
    Draws the SIGNAL parcel-cube icon (isometric cube: lime top facet, paper
    left facet, warm-stone right facet on a graphite tile) with GDI+
    (System.Drawing) at a large supersampled size, downsamples with high-quality
    bicubic interpolation and writes:
      apps/desktop/src-tauri/icons/icon.ico     (16,20,24,32,40,48,64,128,256; PNG frames)
      apps/desktop/src-tauri/icons/icon.png     (512)
      apps/desktop/src-tauri/icons/32x32.png
      apps/desktop/src-tauri/icons/128x128.png
      docs/screenshots/10-app-icon.png          (preview on Ink & Signal / Paper & Signal panels)

    Deterministic: no external assets or fonts are required for the icons
    themselves; only the preview labels use the system UI font.

.EXAMPLE
    pwsh -NoProfile -File scripts/gen-icons.ps1
#>
[CmdletBinding()]
param(
    [string]$IconsDir = '',
    [string]$PreviewPath = ''
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $IconsDir) {
    $IconsDir = Join-Path $repoRoot 'apps\desktop\src-tauri\icons'
}
if (-not $PreviewPath) {
    $PreviewPath = Join-Path $repoRoot 'docs\screenshots\10-app-icon.png'
}

$Lime = [System.Drawing.ColorTranslator]::FromHtml('#C8F05A')
$TileTop = [System.Drawing.ColorTranslator]::FromHtml('#171A1F')
$TileBottom = [System.Drawing.ColorTranslator]::FromHtml('#090A0C')
$BorderTop = [System.Drawing.Color]::FromArgb(210, 92, 100, 112)
$BorderBottom = [System.Drawing.Color]::FromArgb(130, 38, 42, 48)

function New-RoundedRectPath {
    param(
        [single]$X,
        [single]$Y,
        [single]$Width,
        [single]$Height,
        [single]$Radius
    )
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $Radius * 2.0
    $path.AddArc($X, $Y, $d, $d, 180, 90)
    $path.AddArc($X + $Width - $d, $Y, $d, $d, 270, 90)
    $path.AddArc($X + $Width - $d, $Y + $Height - $d, $d, $d, 0, 90)
    $path.AddArc($X, $Y + $Height - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

function New-SignalIconBitmap {
    param(
        [int]$Size,
        [int]$Supersample = 0
    )
    if ($Supersample -le 0) {
        # Draw at least 1024px (or 8x for large frames) and downsample.
        $Supersample = [Math]::Max(4, [int][Math]::Ceiling(1024.0 / $Size))
    }
    $canvas = $Size * $Supersample
    $bmp = New-Object System.Drawing.Bitmap($canvas, $canvas, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)

    $s = [single]($canvas / 32.0)

    # Graphite rounded tile (0.4 units inset so the border is not clipped).
    $tile = New-RoundedRectPath (0.4 * $s) (0.4 * $s) (31.2 * $s) (31.2 * $s) (7.2 * $s)
    $fillRect = New-Object System.Drawing.RectangleF(0, 0, $canvas, $canvas)
    $fillBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        $fillRect, $TileTop, $TileBottom, [single]48.0)
    $g.FillPath($fillBrush, $tile)

    # Subtle top-to-bottom highlight border.
    $borderRect = New-Object System.Drawing.RectangleF(0, 0, $canvas, $canvas)
    $borderBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        $borderRect, $BorderTop, $BorderBottom, [single]90.0)
    $borderPen = New-Object System.Drawing.Pen($borderBrush, [single](0.85 * $s))
    $borderPen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $g.DrawPath($borderPen, $tile)

    # SIGNAL parcel: a clean isometric cube. Lime top facet, warm paper left facet,
    # warm-stone right facet. Each face is inset slightly toward its centroid so the
    # thin graphite seams stay crisp at 16-24px. No letters, no extra dots.
    $paperBrush = New-Object System.Drawing.SolidBrush([System.Drawing.ColorTranslator]::FromHtml('#F2F0E9'))
    $stoneBrush = New-Object System.Drawing.SolidBrush([System.Drawing.ColorTranslator]::FromHtml('#9A978E'))
    $limeBrush = New-Object System.Drawing.SolidBrush($Lime)

    $topFace = @(
        (New-Object System.Drawing.PointF((16.0 * $s), (4.9 * $s))),
        (New-Object System.Drawing.PointF((26.3 * $s), (10.0 * $s))),
        (New-Object System.Drawing.PointF((16.0 * $s), (15.2 * $s))),
        (New-Object System.Drawing.PointF((5.7 * $s), (10.0 * $s)))
    )
    $leftFace = @(
        (New-Object System.Drawing.PointF((5.4 * $s), (10.47 * $s))),
        (New-Object System.Drawing.PointF((15.7 * $s), (15.67 * $s))),
        (New-Object System.Drawing.PointF((15.7 * $s), (26.73 * $s))),
        (New-Object System.Drawing.PointF((5.4 * $s), (21.63 * $s)))
    )
    $rightFace = @(
        (New-Object System.Drawing.PointF((16.3 * $s), (15.67 * $s))),
        (New-Object System.Drawing.PointF((26.6 * $s), (10.47 * $s))),
        (New-Object System.Drawing.PointF((26.6 * $s), (21.63 * $s))),
        (New-Object System.Drawing.PointF((16.3 * $s), (26.73 * $s)))
    )
    $g.FillPolygon($limeBrush, [System.Drawing.PointF[]]$topFace)
    $g.FillPolygon($paperBrush, [System.Drawing.PointF[]]$leftFace)
    $g.FillPolygon($stoneBrush, [System.Drawing.PointF[]]$rightFace)

    $limeBrush.Dispose()
    $paperBrush.Dispose()
    $stoneBrush.Dispose()
    $borderPen.Dispose()
    $borderBrush.Dispose()
    $fillBrush.Dispose()
    $tile.Dispose()
    $g.Dispose()

    if ($canvas -eq $Size) {
        return $bmp
    }
    $small = New-Object System.Drawing.Bitmap($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $sg = [System.Drawing.Graphics]::FromImage($small)
    $sg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $sg.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $sg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $dstRect = New-Object System.Drawing.Rectangle(0, 0, $Size, $Size)
    $sg.DrawImage($bmp, $dstRect, 0, 0, $canvas, $canvas, [System.Drawing.GraphicsUnit]::Pixel)
    $sg.Dispose()
    $bmp.Dispose()
    return $small
}

function Write-Ico {
    param(
        [string]$Path,
        [int[]]$Sizes
    )
    $frames = New-Object System.Collections.ArrayList
    foreach ($size in $Sizes) {
        $bmp = New-SignalIconBitmap -Size $size
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        [void]$frames.Add(@($size, $ms.ToArray()))
        $ms.Dispose()
        $bmp.Dispose()
    }

    $dir = Split-Path -Parent $Path
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $stream = [System.IO.File]::Open($Path, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write)
    $writer = New-Object System.IO.BinaryWriter($stream)
    try {
        # ICONDIR
        $writer.Write([UInt16]0)
        $writer.Write([UInt16]1)
        $writer.Write([UInt16]$frames.Count)
        $offset = 6 + 16 * $frames.Count
        foreach ($frame in $frames) {
            $size = [int]$frame[0]
            $data = [byte[]]$frame[1]
            $dim = [byte]0
            if ($size -lt 256) { $dim = [byte]$size }
            $writer.Write($dim)            # bWidth
            $writer.Write($dim)            # bHeight
            $writer.Write([byte]0)         # bColorCount
            $writer.Write([byte]0)         # bReserved
            $writer.Write([UInt16]1)       # wPlanes
            $writer.Write([UInt16]32)      # wBitCount
            $writer.Write([UInt32]$data.Length)
            $writer.Write([UInt32]$offset)
            $offset += $data.Length
        }
        foreach ($frame in $frames) {
            $writer.Write([byte[]]$frame[1])
        }
        $writer.Flush()
    }
    finally {
        $writer.Dispose()
        $stream.Dispose()
    }
}

function Save-Png {
    param(
        [System.Drawing.Bitmap]$Bitmap,
        [string]$Path
    )
    $dir = Split-Path -Parent $Path
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $Bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
}

function New-PreviewBitmap {
    param([int]$Width = 860, [int]$Height = 420)
    $preview = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($preview)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

    $ink = [System.Drawing.ColorTranslator]::FromHtml('#0B0C0E')
    $paper = [System.Drawing.ColorTranslator]::FromHtml('#F2EEE5')
    $paperText = [System.Drawing.ColorTranslator]::FromHtml('#141517')
    $mutedDark = [System.Drawing.ColorTranslator]::FromHtml('#9A9FA8')
    $mutedLight = [System.Drawing.ColorTranslator]::FromHtml('#665F55')

    $half = [int]($Width / 2)
    $g.FillRectangle((New-Object System.Drawing.SolidBrush($ink)), 0, 0, $half, $Height)
    $g.FillRectangle((New-Object System.Drawing.SolidBrush($paper)), $half, 0, $Width - $half, $Height)

    $display = New-Object System.Drawing.Font('Segoe UI Variable Display', 17, [System.Drawing.FontStyle]::Bold)
    $small = New-Object System.Drawing.Font('Cascadia Mono', 9, [System.Drawing.FontStyle]::Regular)
    $fallback = New-Object System.Drawing.Font('Segoe UI', 17, [System.Drawing.FontStyle]::Bold)

    $big = New-SignalIconBitmap -Size 240
    $g.DrawImage($big, [int](($half - 240) / 2), 58, 240, 240)
    $big.Dispose()

    $titleFont = $display
    $titleBrush = New-Object System.Drawing.SolidBrush([System.Drawing.ColorTranslator]::FromHtml('#F4F1EA'))
    $title = 'win-package-hub'
    $titleSize = $g.MeasureString($title, $titleFont)
    $g.DrawString($title, $titleFont, $titleBrush, [single](($half - $titleSize.Width) / 2), [single]316)
    $sub = 'app + tray icon'
    $subSize = $g.MeasureString($sub, $small)
    $subBrush = New-Object System.Drawing.SolidBrush($mutedDark)
    $g.DrawString($sub, $small, $subBrush, [single](($half - $subSize.Width) / 2), [single]348)

    # Right panel: real-size frames on Paper & Signal.
    $x0 = $half + 36
    $g.DrawString('16 / 20 / 24 / 32 / 40 / 48 / 64 px', $small, (New-Object System.Drawing.SolidBrush($mutedLight)), [single]$x0, [single]36)
    $sizes = @(16, 20, 24, 32, 40, 48, 64)
    $cursorX = $x0
    $baseline = 118
    foreach ($sz in $sizes) {
        $frame = New-SignalIconBitmap -Size $sz
        $g.DrawImage($frame, [int]$cursorX, [int]($baseline - $sz), $sz, $sz)
        $label = "$sz"
        $g.DrawString($label, $small, (New-Object System.Drawing.SolidBrush($mutedLight)), [single]$cursorX, [single]($baseline + 12))
        $frame.Dispose()
        $cursorX += [Math]::Max(40, $sz + 14)
    }

    # Bigger sizes in a row below.
    $g.DrawString('128 px / 256 px (scaled)', $small, (New-Object System.Drawing.SolidBrush($mutedLight)), [single]$x0, [single]180)
    $f128 = New-SignalIconBitmap -Size 128
    $g.DrawImage($f128, $x0, 208, 128, 128)
    $f128.Dispose()
    $f256 = New-SignalIconBitmap -Size 256
    $f256small = New-SignalIconBitmap -Size 160
    $g.DrawImage($f256small, ($x0 + 150), 208, 160, 160)
    $f256.Dispose()
    $f256small.Dispose()

    $g.DrawString('parcel cube · graphite #0B0C0E / lime #C8F05A', $small, (New-Object System.Drawing.SolidBrush($mutedLight)), [single]$x0, [single]384)

    $titleBrush.Dispose()
    $subBrush.Dispose()
    $display.Dispose()
    $fallback.Dispose()
    $small.Dispose()
    $g.Dispose()
    return $preview
}

New-Item -ItemType Directory -Force -Path $IconsDir | Out-Null

$icoPath = Join-Path $IconsDir 'icon.ico'
Write-Ico -Path $icoPath -Sizes @(16, 20, 24, 32, 40, 48, 64, 128, 256)

$pngTargets = @(
    @{ Name = 'icon.png'; Size = 512 },
    @{ Name = '32x32.png'; Size = 32 },
    @{ Name = '128x128.png'; Size = 128 }
)
foreach ($target in $pngTargets) {
    $bmp = New-SignalIconBitmap -Size ([int]$target.Size)
    Save-Png -Bitmap $bmp -Path (Join-Path $IconsDir $target.Name)
    $bmp.Dispose()
}

$preview = New-PreviewBitmap
Save-Png -Bitmap $preview -Path $PreviewPath
$preview.Dispose()

Write-Host ("Generated {0} ({1} bytes)" -f $icoPath, (Get-Item -LiteralPath $icoPath).Length)
foreach ($target in $pngTargets) {
    $path = Join-Path $IconsDir $target.Name
    Write-Host ("Generated {0} ({1} bytes)" -f $path, (Get-Item -LiteralPath $path).Length)
}
Write-Host ("Generated {0} ({1} bytes)" -f $PreviewPath, (Get-Item -LiteralPath $PreviewPath).Length)
