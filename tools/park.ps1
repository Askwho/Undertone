# Shows a window of a test copy of Undertone off-screen, without giving it focus, so its
# page draws and can be captured (tools\drive.mjs --shot) while staying out of the way.
#
#   park.ps1                                   list the test copy's windows
#   park.ps1 -Title "Undertone"                park the main window
#   park.ps1 -Title "Undertone" -Width 1770 -Height 1140     ...at a given size (pixels)
#   park.ps1 -Title "Undertone controls"       park the in-game controls
#   park.ps1 -Title "Undertone" -Hide          hide it again
#
# -Process names the test copy's executable (default undertone-dev), so the copy you
# listen with is never touched.
param([string]$Title = "", [int]$Width = 0, [int]$Height = 0, [switch]$Hide, [string]$Process = "undertone-dev")
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public class UndertonePark {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  public struct RECT { public int L,T,R,B; }
  public static List<string> List(uint[] pids) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (Array.IndexOf(pids, p) >= 0) { var s = new StringBuilder(256); GetWindowText(h, s, 256); RECT r; GetWindowRect(h, out r);
        if (s.Length > 0) o.Add(h.ToInt64() + "|" + s + "|" + (IsWindowVisible(h) ? "shown" : "hidden") + "|" + r.L + "," + r.T + " " + (r.R-r.L) + "x" + (r.B-r.T)); }
      return true; }, IntPtr.Zero);
    return o;
  }
}
"@
[UndertonePark]::SetProcessDPIAware() | Out-Null
$pids = [uint32[]]@(Get-Process $Process -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
if (-not $pids.Count) { throw "$Process is not running" }
$all = [UndertonePark]::List($pids)
if (-not $Title) { $all; return }
$row = $all | Where-Object { ($_ -split "\|")[1] -eq $Title } | Select-Object -First 1
if (-not $row) { throw "window '$Title' not found among: $($all -join '; ')" }
$h = [IntPtr][int64](($row -split "\|")[0])
if ($Hide) { [UndertonePark]::ShowWindow($h, 0) | Out-Null; "hidden"; return }
# SWP_NOZORDER 0x4, SWP_NOACTIVATE 0x10, SWP_SHOWWINDOW 0x40; SWP_NOSIZE 0x1 when no size is given.
$flags = 0x4 -bor 0x10 -bor 0x40
if (-not $Width -or -not $Height) { $flags = $flags -bor 0x1 }
[UndertonePark]::SetWindowPos($h, [IntPtr]::Zero, -6000, 200, $Width, $Height, $flags) | Out-Null
"parked"
