param([string]$New, [string]$Smoke, [string]$Out)
. (Join-Path $PSScriptRoot 'smoke-common.ps1')
. (Join-Path $PSScriptRoot 'smoke-desktop.ps1')
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$look = Join-Path $env:TEMP 'look.ps1'
[IO.File]::WriteAllText($look, @'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type 'using System.Runtime.InteropServices; public static class D { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n); }'
[void][D]::SetProcessDPIAware()
$w = [D]::GetSystemMetrics(0); $h = [D]::GetSystemMetrics(1)
$b = New-Object Drawing.Bitmap $w, $h; $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
"fresh ${w}x$h virtual $([Windows.Forms.SystemInformation]::VirtualScreen): " + ((@(100,100),@(1000,700),@(1100,100),@(100,800),@(1500,900) | % { $x=[math]::Min($_[0],$w-1); $y=[math]::Min($_[1],$h-1); $c=$b.GetPixel($x,$y); "$x,$y=$($c.R)/$($c.G)/$($c.B)" }) -join '  ')
'@)
Add-Type 'using System; using System.Runtime.InteropServices; public static class P { [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t); [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t); }'
function Look($what) {
  Write-Host "== $what, process says $([Desktop]::Screen())"
  & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $look | Write-Host
  $progman = [P]::FindWindow('Progman', $null)
  Write-Host "   Progman $([Native]::RectOf($progman))"
  foreach ($c in 'SHELLDLL_DefView', 'WorkerW') { $w = [P]::FindWindowEx($progman, [IntPtr]::Zero, $c, $null); if ($w -ne [IntPtr]::Zero) { Write-Host "   $c $([Native]::RectOf($w))" } }
  Write-Host "   taskbar $([Native]::RectOf([P]::FindWindow('Shell_TrayWnd', $null)))"
}
foreach ($kind in 'the runner''s Explorer', 'the lowered one') {
  Write-Host "######## $kind"
  if ($kind -like '*lowered*') { Stop-Desktop; [void](Start-Desktop) }
  [void][Desktop]::Clear(); Start-Sleep 1
  Look 'at first'
  Write-Host ([Desktop]::SetScreen('1920x1080')); Start-Sleep 3; [void][Desktop]::Clear(); Start-Sleep 1; Look 'a moment later'
  Start-Sleep 20; Look 'later'
  Stop-Desktop; [void](Start-Desktop); [void][Desktop]::Clear(); Start-Sleep 3; Look 'a new Explorer in this resolution'
  Write-Host ([Desktop]::SetScreen('1024x768')); Start-Sleep 5; Look 'back'
}
