<#
  Screen capture for the Tinydial test session on Windows (see
  .claude/windows-test-brief.md). Captures layered windows too (CaptureBlt),
  in physical pixels (the script is per-monitor DPI aware).

  Usage (from Git Bash or PowerShell):
    powershell -NoProfile -ExecutionPolicy Bypass -File .claude/windows/capture.ps1 -Out cap.png
        the whole primary screen
    ... -Out bubble.png -Bubble
        the bottom centre of the screen that holds the mouse, 900 x 360 px:
        the bubble with its shadow, above the taskbar
    ... -Out part.png -X 100 -Y 200 -W 640 -H 360
        a given rectangle (virtual-screen coordinates)
  Prints the rectangle captured.
#>
param(
    [string]$Out = "capture.png",
    [int]$X = 0,
    [int]$Y = 0,
    [int]$W = 0,
    [int]$H = 0,
    [switch]$Bubble
)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
# BitBlt itself: Graphics.CopyFromScreen rejects SRCCOPY | CAPTUREBLT under
# Windows PowerShell 5 (.NET Framework checks the value against its enum).
Add-Type -ReferencedAssemblies System.Drawing @"
using System;
using System.Drawing;
using System.Runtime.InteropServices;
public static class TinydialCapture {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hwnd, IntPtr hdc);
    [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr dst, int x, int y, int w, int h, IntPtr src, int sx, int sy, uint rop);
    const uint SRCCOPY = 0x00CC0020, CAPTUREBLT = 0x40000000;
    // Copies the virtual screen at (x, y) into the bitmap, layered windows included.
    public static bool Grab(Bitmap bitmap, int x, int y) {
        using (Graphics graphics = Graphics.FromImage(bitmap)) {
            IntPtr dst = graphics.GetHdc();
            IntPtr screen = GetDC(IntPtr.Zero);
            bool done = BitBlt(dst, 0, 0, bitmap.Width, bitmap.Height, screen, x, y, SRCCOPY | CAPTUREBLT);
            ReleaseDC(IntPtr.Zero, screen);
            graphics.ReleaseHdc(dst);
            return done;
        }
    }
}
"@
# DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, before any screen is read.
[void][TinydialCapture]::SetProcessDpiAwarenessContext([IntPtr]-4)

if ($Bubble) {
    $screen = [System.Windows.Forms.Screen]::FromPoint([System.Windows.Forms.Cursor]::Position)
    $work = $screen.WorkingArea
    $W = [Math]::Min(900, $work.Width)
    $H = [Math]::Min(360, $work.Height)
    $X = $work.X + [int](($work.Width - $W) / 2)
    $Y = $work.Bottom - $H
} elseif ($W -le 0 -or $H -le 0) {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $X = $bounds.X; $Y = $bounds.Y; $W = $bounds.Width; $H = $bounds.Height
}

$bitmap = New-Object System.Drawing.Bitmap $W, $H
if (-not [TinydialCapture]::Grab($bitmap, $X, $Y)) { Write-Error "BitBlt failed" }
$bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$bitmap.Dispose()
Write-Output "captured $W x $H at ($X, $Y) -> $Out"
