# Generates crates/app/assets/icon.png (256x256) and crates/app/assets/icon.ico
# (16, 32, 48, 256 px) with no external dependencies beyond .NET System.Drawing.
#
# Run from anywhere:
#   powershell -ExecutionPolicy Bypass -File crates/app/assets/generate_icon.ps1

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Drawing

$outDir = $PSScriptRoot
$pngPath = Join-Path $outDir 'icon.png'
$icoPath = Join-Path $outDir 'icon.ico'

function New-RoundedRectPath {
    param([float]$X, [float]$Y, [float]$W, [float]$H, [float]$R)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $R * 2.0
    $path.AddArc($X, $Y, $d, $d, 180, 90)
    $path.AddArc($X + $W - $d, $Y, $d, $d, 270, 90)
    $path.AddArc($X + $W - $d, $Y + $H - $d, $d, $d, 0, 90)
    $path.AddArc($X, $Y + $H - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

function Render-IconBitmap {
    param([int]$Size)

    $bmp = New-Object System.Drawing.Bitmap($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)

    # Work in normalized 0..256 coordinate space so every size shares identical geometry.
    $scale = $Size / 256.0
    $g.ScaleTransform($scale, $scale)

    # Dark rounded square background.
    $pad = 12.0
    $bgSize = 256.0 - 2.0 * $pad
    $bgPath = New-RoundedRectPath -X $pad -Y $pad -W $bgSize -H $bgSize -R 48.0
    $bgBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.PointF(128.0, $pad)),
        (New-Object System.Drawing.PointF(128.0, ($pad + $bgSize))),
        [System.Drawing.Color]::FromArgb(255, 36, 42, 54),
        [System.Drawing.Color]::FromArgb(255, 22, 26, 34)
    )
    $g.FillPath($bgBrush, $bgPath)

    $borderPen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 64, 74, 94), 4.0)
    $g.DrawPath($borderPen, $bgPath)

    # Isometric yellow cube centered slightly above middle.
    $cx = 128.0
    $cy = 120.0
    $r = 70.0
    $dx = $r * 0.8660254  # cos(30 deg)
    $dy = $r * 0.5        # sin(30 deg)

    $pCenter = New-Object System.Drawing.PointF($cx, $cy)
    $pTop    = New-Object System.Drawing.PointF($cx, ($cy - $r))
    $pTopR   = New-Object System.Drawing.PointF(($cx + $dx), ($cy - $dy))
    $pBotR   = New-Object System.Drawing.PointF(($cx + $dx), ($cy + $dy))
    $pBot    = New-Object System.Drawing.PointF($cx, ($cy + $r))
    $pBotL   = New-Object System.Drawing.PointF(($cx - $dx), ($cy + $dy))
    $pTopL   = New-Object System.Drawing.PointF(($cx - $dx), ($cy - $dy))

    $topBrush   = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 250, 224, 82))
    $leftBrush  = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 229, 178, 32))
    $rightBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 194, 138, 18))

    $g.FillPolygon($topBrush,   [System.Drawing.PointF[]]@($pTop, $pTopR, $pCenter, $pTopL))
    $g.FillPolygon($leftBrush,  [System.Drawing.PointF[]]@($pTopL, $pCenter, $pBot, $pBotL))
    $g.FillPolygon($rightBrush, [System.Drawing.PointF[]]@($pCenter, $pTopR, $pBotR, $pBot))

    $edgePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 92, 62, 8), 4.5)
    $edgePen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $g.DrawPolygon($edgePen, [System.Drawing.PointF[]]@($pTop, $pTopR, $pBotR, $pBot, $pBotL, $pTopL))
    $g.DrawLine($edgePen, $pCenter, $pTopL)
    $g.DrawLine($edgePen, $pCenter, $pTopR)
    $g.DrawLine($edgePen, $pCenter, $pBot)

    # Code mark badge "</>" in the lower-right corner.
    $badgePath = New-RoundedRectPath -X 134.0 -Y 164.0 -W 96.0 -H 64.0 -R 16.0
    $badgeBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(245, 24, 30, 42))
    $badgePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 96, 178, 255), 4.0)
    $g.FillPath($badgeBrush, $badgePath)
    $g.DrawPath($badgePen, $badgePath)

    # Vector strokes for "< / >" so it stays crisp down to 16x16.
    $codePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 240, 246, 255), 6.5)
    $codePen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $codePen.EndCap   = [System.Drawing.Drawing2D.LineCap]::Round
    $codePen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round

    # '<'
    $g.DrawLines($codePen, [System.Drawing.PointF[]]@(
        (New-Object System.Drawing.PointF(165.0, 183.0)),
        (New-Object System.Drawing.PointF(150.0, 196.0)),
        (New-Object System.Drawing.PointF(165.0, 209.0))
    ))
    # '/'
    $g.DrawLine($codePen,
        (New-Object System.Drawing.PointF(189.0, 179.0)),
        (New-Object System.Drawing.PointF(175.0, 213.0))
    )
    # '>'
    $g.DrawLines($codePen, [System.Drawing.PointF[]]@(
        (New-Object System.Drawing.PointF(199.0, 183.0)),
        (New-Object System.Drawing.PointF(214.0, 196.0)),
        (New-Object System.Drawing.PointF(199.0, 209.0))
    ))

    $codePen.Dispose()
    $badgePen.Dispose()
    $badgeBrush.Dispose()
    $badgePath.Dispose()
    $edgePen.Dispose()
    $topBrush.Dispose()
    $leftBrush.Dispose()
    $rightBrush.Dispose()
    $borderPen.Dispose()
    $bgBrush.Dispose()
    $bgPath.Dispose()
    $g.Dispose()

    return $bmp
}

$sizes = @(16, 32, 48, 256)
$pngFrames = @{}

foreach ($s in $sizes) {
    $bmp = Render-IconBitmap -Size $s
    if ($s -eq 256) {
        $bmp.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)
    }
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $pngFrames[$s] = $ms.ToArray()
    $ms.Dispose()
    $bmp.Dispose()
}

# Write multi-resolution .ico (PNG payloads; supported on Windows Vista+ and Inno Setup).
$fs = [System.IO.File]::Open($icoPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write)
$bw = New-Object System.IO.BinaryWriter($fs)

$bw.Write([uint16]0)             # Reserved
$bw.Write([uint16]1)             # Type: 1 = ICON
$bw.Write([uint16]$sizes.Count)  # Image count

$offset = 6 + 16 * $sizes.Count
foreach ($s in $sizes) {
    $bytes = $pngFrames[$s]
    $dim = if ($s -ge 256) { [byte]0 } else { [byte]$s }
    $bw.Write($dim)              # Width
    $bw.Write($dim)              # Height
    $bw.Write([byte]0)           # ColorCount
    $bw.Write([byte]0)           # Reserved
    $bw.Write([uint16]1)         # Planes
    $bw.Write([uint16]32)        # BitCount
    $bw.Write([uint32]$bytes.Length)
    $bw.Write([uint32]$offset)
    $offset += $bytes.Length
}
foreach ($s in $sizes) {
    $bw.Write($pngFrames[$s])
}

$bw.Dispose()
$fs.Dispose()

Write-Host "Generated $pngPath and $icoPath"
