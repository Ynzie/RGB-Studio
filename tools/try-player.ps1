param([string]$Out)
. (Join-Path $PSScriptRoot 'smoke-common.ps1')
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Tree {
  delegate bool OnWindow(IntPtr w, IntPtr m);
  [DllImport("user32.dll")] static extern bool EnumWindows(OnWindow e, IntPtr m);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, OnWindow e, IntPtr m);
  [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr w, out int pid);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr w, uint how);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr w, StringBuilder t, int n);
  public static string Class(IntPtr w) { var t = new StringBuilder(200); GetClassName(w, t, 200); return t.ToString(); }
  public static List<string> Of(int pid) {
    var all = new List<string>();
    OnWindow each = (w, m) => { int o; GetWindowThreadProcessId(w, out o); if (o == pid) {
      var s = Class(w) + " visible=" + IsWindowVisible(w); IntPtr p = GetAncestor(w, 1);
      while (p != IntPtr.Zero) { s += " < " + Class(p); p = GetAncestor(p, 1); } all.Add(s); } return true; };
    EnumWindows((w, m) => { each(w, m); EnumChildWindows(w, each, IntPtr.Zero); return true; }, IntPtr.Zero);
    return all; }
}
'@
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
Note "$((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)"
Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' | Format-List EnableLUA, ConsentPromptBehaviorAdmin, FilterAdministratorToken | Out-String | Write-Host
Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' | Format-List AutoRestartShell, Shell | Out-String | Write-Host
Get-Service seclogon | Format-List Status, StartType | Out-String | Write-Host
[Windows.Forms.Screen]::AllScreens | Out-String | Write-Host
$picture = Join-Path $env:PUBLIC 'my wallpaper.png'
$b = New-Object Drawing.Bitmap 640, 400
$g = [Drawing.Graphics]::FromImage($b); $g.Clear([Drawing.Color]::FromArgb(230, 20, 120)); $b.Save($picture)
function Try-Player($name) {
  Start-Case $name
  Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { Note "explorer $($_.Id) elevated $([Native]::IsElevated($_.Id))" }
  $log = Join-Path $env:PUBLIC 'player.txt'
  Remove-Item $log -ErrorAction SilentlyContinue
  $id = Start-WithoutAdmin "cmd.exe /c `"`"$root\bin\frame-rust\frame-tools.exe`" run-wallpaper `"$picture`" --no-tray --config `"$env:PUBLIC\cfg.json`" --monitor \\.\DISPLAY1 --fps 30 --mute > `"$log`" 2>&1`""
  Start-Sleep 12
  $p = Get-Process frame-tools -ErrorAction SilentlyContinue
  if ($p) { Note "player $($p.Id) elevated $([Native]::IsElevated($p.Id))"; [Tree]::Of($p.Id) | ForEach-Object { Note $_ } } else { Note 'no player' }
  Get-Content $log | ForEach-Object { Write-Host "    | $_" }
  (New-Object -ComObject Shell.Application).MinimizeAll(); Start-Sleep 2
  Save-Screenshot (Join-Path $Out "$name.png")
  $s = New-Object Drawing.Bitmap (Join-Path $Out "$name.png")
  Note "pixel $($s.GetPixel(500, 400)) $($s.GetPixel(900, 600))"; $s.Dispose()
  if ($p) { Stop-Process -Id $p.Id -Force }
  Start-Sleep 2
}
Try-Player 'as-it-is'
Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' AutoRestartShell 0
Get-Process explorer | Stop-Process -Force
Start-Sleep 5
Note "explorers after stop: $(@(Get-Process explorer -ErrorAction SilentlyContinue).Count)"
function Watch-Explorer($id) {
  $p = Get-Process -Id $id -ErrorAction SilentlyContinue
  if ($p) { [void]$p.Handle }
  foreach ($i in 1..12) { Start-Sleep 1; Note "$i s: $((Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Id) elevated $([Native]::IsElevated($_.Id))" }) -join ', ')$(if ($p -and $p.HasExited) { " exit code $($p.ExitCode)" })" }
}
Note 'explorer by its path'
Watch-Explorer (Start-WithoutAdmin "$env:SystemRoot\explorer.exe")
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) {
  Note 'explorer through a lowered cmd start'
  Watch-Explorer (Start-WithoutAdmin 'cmd.exe /c start explorer.exe')
}
Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = (Get-Date).AddMinutes(-3) } -ErrorAction SilentlyContinue | Select-Object -First 15 | ForEach-Object { Note "$($_.ProviderName) $($_.Id): $(("$($_.Message)" -replace '\s+', ' '))" }
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) {
  Note 'explorer as it was, elevated'
  Start-Process "$env:SystemRoot\explorer.exe"; Start-Sleep 8
  Note "$((Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Id) elevated $([Native]::IsElevated($_.Id))" }) -join ', ')"
}
Try-Player 'lowered'
exit 0
