# Sends a key chord, e.g. keys.ps1 0x11,0x12,0x27  (Ctrl, Alt, Right)
param([string]$Codes)
Add-Type @"
using System; using System.Runtime.InteropServices;
public class K { [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e); }
"@
$ks = $Codes.Split(",") | ForEach-Object { [byte][Convert]::ToInt32($_.Trim(), 16) }
foreach ($k in $ks) { $ext = if ($k -ge 0x21 -and $k -le 0x28) { 1 } else { 0 }; [K]::keybd_event($k, 0, $ext, [UIntPtr]::Zero) }
Start-Sleep -Milliseconds 40
[array]::Reverse($ks)
foreach ($k in $ks) { $ext = if ($k -ge 0x21 -and $k -le 0x28) { 1 } else { 0 }; [K]::keybd_event($k, 0, 2 -bor $ext, [UIntPtr]::Zero) }
