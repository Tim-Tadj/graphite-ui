<#
.SYNOPSIS
Captures every gallery page, every openable overlay, the 3D example, the 2D
canvas with its gestures staged, the drafting and sheets examples and the video player, in the light and the dark theme, into docs/images.

.DESCRIPTION
Each image is one launch of an example, set up through its environment
variables. The window opens in the background, is parked beyond the edge of the
desktop and is read with PrintWindow, so neither the mouse nor the keyboard is
used. A launch that shows no window, or an image that comes out blank, is tried
again.

.EXAMPLE
./scripts/capture-gallery.ps1
./scripts/capture-gallery.ps1 -Only tables, overlay-menu, viewport
#>
param(
    # Image names without the theme, such as `tables`, `overlay-menu` or `viewport`.
    [string[]]$Only = @(),
    [string]$Size = '1280x960',
    # Pages whose samples need more room than that, by image name.
    [hashtable]$PageSizes = @{
        'controls'                 = '1280x1020'
        'forms-and-layout'         = '1280x1400'
        'numbers-choices-and-text' = '1280x1000'
        'trees'                    = '1600x1290'
        'panes-and-sidebars'       = '1280x1400'
        'files-and-clipboard'      = '1280x1040'
        'application-chrome'       = '1280x1640'
        'more-components'          = '1280x1240'
        'scrollbars'               = '1280x1100'
        'settings-and-shortcuts'   = '1280x1300'
        'tiles'                    = '1280x1240'
        'player'                   = '960x600'
        'canvas-gesture'           = '720x400'
        'drafting'                 = '960x600'
    },
    [int]$SettleSeconds = 2,
    [int]$ViewportSettleSeconds = 10,
    [int]$WindowTimeoutSeconds = 60,
    [int]$Attempts = 3
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'gallery-index.ps1')
. (Join-Path $PSScriptRoot 'build-env.ps1')
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -ReferencedAssemblies System.Drawing @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class WindowShot {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] static extern bool SetWindowPos(
        IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    public static void UsePhysicalPixels() { SetThreadDpiAwarenessContext(new IntPtr(-4)); }

    // To the bottom of the stack at (x, y), keeping its size and not activating it.
    public static void Park(IntPtr window, int x, int y) {
        SetWindowPos(window, new IntPtr(1), x, y, 0, 0, 0x0001 | 0x0010);
    }

    // The client area, rendered by the compositor even when it is not on screen.
    public static Bitmap Capture(IntPtr window) {
        RECT rect;
        if (!GetClientRect(window, out rect) || rect.R <= 0 || rect.B <= 0) return null;
        var bitmap = new Bitmap(rect.R, rect.B, PixelFormat.Format32bppArgb);
        using (var graphics = Graphics.FromImage(bitmap)) {
            var dc = graphics.GetHdc();
            bool printed = PrintWindow(window, dc, 1 | 2);
            graphics.ReleaseHdc(dc);
            if (!printed) { bitmap.Dispose(); return null; }
        }
        return bitmap;
    }

    // How many of a grid of sampled pixels differ from the top left one.
    public static int Variety(Bitmap bitmap) {
        int first = bitmap.GetPixel(0, 0).ToArgb(), different = 0;
        for (int y = 0; y < bitmap.Height; y += 16)
            for (int x = 0; x < bitmap.Width; x += 16)
                if (bitmap.GetPixel(x, y).ToArgb() != first) different++;
        return different;
    }
}
'@
[WindowShot]::UsePhysicalPixels()

$root = Split-Path -Parent $PSScriptRoot
$images = Join-Path $root 'docs/images'
New-Item -ItemType Directory -Force (Join-Path $images 'gallery') | Out-Null
$desktop = [System.Windows.Forms.SystemInformation]::VirtualScreen

function Save-Window([string]$Exe, [hashtable]$Environment, [string]$Out, [int]$Settle) {
    # Returns what went wrong, or nothing once the image is saved.
    $start = New-Object System.Diagnostics.ProcessStartInfo $Exe
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.EnvironmentVariables['GRAPHITE_UI_BACKGROUND'] = '1'
    foreach ($name in $Environment.Keys) { $start.EnvironmentVariables[$name] = $Environment[$name] }
    $process = [System.Diagnostics.Process]::Start($start)
    try {
        $deadline = (Get-Date).AddSeconds($WindowTimeoutSeconds)
        while ($process.MainWindowHandle -eq [IntPtr]::Zero) {
            if ($process.HasExited) { return "exited with code $($process.ExitCode)" }
            if ((Get-Date) -gt $deadline) { return 'showed no window' }
            Start-Sleep -Milliseconds 50
            $process.Refresh()
        }
        [WindowShot]::Park($process.MainWindowHandle, $desktop.Right + 64, $desktop.Top)
        Start-Sleep -Seconds $Settle
        $bitmap = [WindowShot]::Capture($process.MainWindowHandle)
        if (-not $bitmap) { return 'could not be read' }
        try {
            if ([WindowShot]::Variety($bitmap) -lt 50) { return 'came out blank' }
            $bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
        }
        finally { $bitmap.Dispose() }
        return $null
    }
    finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
}

$gallery = Get-GalleryIndex
$shots = @()
foreach ($page in $gallery.Pages) {
    $shots += @{ Name = $page.Slug; File = "gallery/$($page.Slug)"; Exe = 'gallery.exe'; Page = $page.Slug
        Environment = @{ GRAPHITE_UI_TAB = "$($page.Index)" }; Settle = $SettleSeconds }
}
foreach ($overlay in $gallery.Overlays) {
    $page = $gallery.Pages | Where-Object Index -EQ $overlay.Page
    $shots += @{ Name = "overlay-$($overlay.Name)"; File = "gallery/overlay-$($overlay.Name)"; Exe = 'gallery.exe'
        Page = $page.Slug; Environment = @{ GRAPHITE_UI_OPEN = $overlay.Name }; Settle = $SettleSeconds }
}
$shots += @{ Name = 'viewport'; File = 'viewport'; Exe = 'viewport.exe'; Page = 'viewport'
    Environment = @{}; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'viewport-sections'; File = 'viewport-sections'; Exe = 'viewport.exe'; Page = 'viewport'
    Environment = @{ GRAPHITE_3D_SECTION = '1' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'viewport-glyphs'; File = 'viewport-glyphs'; Exe = 'viewport.exe'; Page = 'viewport'
    Environment = @{ GRAPHITE_3D_GLYPHS = '1' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'viewport-volume'; File = 'viewport-volume'; Exe = 'viewport.exe'; Page = 'viewport'
    Environment = @{ GRAPHITE_3D_VOLUME = '1' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'canvas'; File = 'canvas'; Exe = 'canvas.exe'; Page = 'canvas'
    Environment = @{ GRAPHITE_CANVAS_ITEMS = '400' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'canvas-rotated'; File = 'canvas-rotated'; Exe = 'canvas.exe'; Page = 'canvas'
    Environment = @{ GRAPHITE_CANVAS_ITEMS = '400'; GRAPHITE_CANVAS_ROTATE = '0.4' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'canvas-rulers'; File = 'canvas-rulers'; Exe = 'canvas.exe'; Page = 'canvas'
    Environment = @{ GRAPHITE_CANVAS_ITEMS = '400'; GRAPHITE_CANVAS_RULERS = '1' }; Settle = $ViewportSettleSeconds }
foreach ($gesture in 'select', 'box', 'lasso', 'move', 'reshape', 'snap', 'edit') {
    $shots += @{ Name = "canvas-$gesture"; File = "canvas-$gesture"; Exe = 'canvas.exe'; Page = 'canvas-gesture'
        Environment = @{ GRAPHITE_CANVAS_ITEMS = '60'; GRAPHITE_CANVAS_GESTURE = $gesture }; Settle = $ViewportSettleSeconds }
}
foreach ($stage in 'draw', 'measure', 'close', 'centre', 'callout', 'typed') {
    $shots += @{ Name = "canvas-$stage"; File = "canvas-$stage"; Exe = 'drafting.exe'; Page = 'drafting'
        Environment = @{ GRAPHITE_DRAFTING_STAGE = $stage }; Settle = $ViewportSettleSeconds }
}
$shots += @{ Name = 'sheets'; File = 'sheets'; Exe = 'sheets.exe'; Page = 'sheets'
    Environment = @{ GRAPHITE_SHEETS_COLUMNS = '4'; GRAPHITE_SHEETS_SCALE = '0.26' }; Settle = $ViewportSettleSeconds }
$shots += @{ Name = 'player'; File = 'player'; Exe = 'player.exe'; Page = 'player'
    Environment = @{ GRAPHITE_VIDEO_AT = '12.3' }; Settle = $SettleSeconds }

$shots = @($shots | Where-Object { -not $Only -or $Only -contains $_.Name })
$builds = @{
    'gallery.exe'  = '-p', 'graphite-ui', '--example', 'gallery', '--features', 'gallery'
    'viewport.exe' = '-p', 'graphite-ui-3d', '--example', 'viewport'
    'player.exe'   = '-p', 'graphite-ui-media', '--example', 'player'
    'canvas.exe'   = '-p', 'graphite-ui-canvas', '--example', 'canvas'
    'sheets.exe'   = '-p', 'graphite-ui-canvas', '--example', 'sheets'
    'drafting.exe' = '-p', 'graphite-ui-canvas', '--example', 'drafting'
}
# Only the examples the chosen images need, through a warm shared build dir; the
# executables still land in this worktree's target dir.
$target = (cargo metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" | ConvertFrom-Json).target_directory
$null = Set-BuildEnv
$slot = Enter-BuildSlot
$build = Enter-TargetDir $root
$env:CARGO_BUILD_BUILD_DIR = $build.Dir; $env:CARGO_TARGET_DIR = $target
Push-Location $build.Src
try {
    foreach ($exe in @($shots | ForEach-Object { $_.Exe } | Sort-Object -Unique)) {
        $buildArgs = $builds[$exe]
        cargo build --locked @buildArgs
        if ($LASTEXITCODE -ne 0) { throw "$exe did not build." }
    }
    Complete-TargetDir $build
}
finally { Pop-Location; $slot.Dispose(); $build.Lock.Dispose() }
$examples = Join-Path $target 'debug/examples'

$failed = @()
foreach ($shot in $shots) {
    foreach ($theme in 'light', 'dark') {
        $environment = $shot.Environment.Clone()
        $environment['GRAPHITE_UI_SIZE'] = if ($PageSizes[$shot.Page]) { $PageSizes[$shot.Page] } else { $Size }
        if ($theme -eq 'dark') { $environment['GRAPHITE_UI_DARK'] = '1' }
        $out = Join-Path $images "$($shot.File)-$theme.png"
        $problem = 'was not tried'
        for ($attempt = 1; $problem -and $attempt -le $Attempts; $attempt++) {
            $problem = Save-Window (Join-Path $examples $shot.Exe) $environment $out $shot.Settle
            if ($problem) { Write-Warning "$($shot.File)-$theme $problem (attempt $attempt)" }
        }
        if ($problem) { $failed += "$($shot.File)-$theme" } else { Write-Host "captured $($shot.File)-$theme.png" }
    }
}
if ($failed) { throw "Not captured: $($failed -join ', ')" }
