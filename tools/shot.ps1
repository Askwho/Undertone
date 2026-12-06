# Captures an Undertone window (even when covered) with PrintWindow. Usage: shot.ps1 <title> <out.png>
param([string]$Title = "Undertone", [string]$Out)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class PW {
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint f);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern IntPtr FindWindow(string c, string t);
  public struct RECT { public int L,T,R,B; }
}
"@
[PW]::SetProcessDPIAware() | Out-Null
$h = [PW]::FindWindow([NullString]::Value, $Title)
if ($h -eq [IntPtr]::Zero -and $Title -eq "Undertone") { $h = (Get-Process undertone | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1).MainWindowHandle }
if ($h -eq [IntPtr]::Zero) { throw "window '$Title' not found" }
$r = New-Object PW+RECT; [PW]::GetWindowRect($h, [ref]$r) | Out-Null
$bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
$g = [System.Drawing.Graphics]::FromImage($bmp); $hdc = $g.GetHdc()
[PW]::PrintWindow($h, $hdc, 2) | Out-Null
$g.ReleaseHdc($hdc); $bmp.Save($Out); "$($bmp.Width)x$($bmp.Height)"
