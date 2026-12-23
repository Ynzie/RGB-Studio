param([string]$New, [string]$Smoke, [string]$Out)
. (Join-Path $PSScriptRoot 'smoke-common.ps1')
. (Join-Path $PSScriptRoot 'smoke-desktop.ps1')
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$video = Join-Path $env:PUBLIC 'v.avi'; New-Video $video ([Drawing.Color]::FromArgb(20, 170, 90))
$image = Join-Path $env:PUBLIC 'v.png'; New-Picture $image ([Drawing.Color]::FromArgb(230, 20, 120))
[void](Invoke-Setup (Resolve-Path $New).Path '/S')
Stop-Desktop; [void](Start-Desktop)
$look = Join-Path $env:TEMP 'look.ps1'
[IO.File]::WriteAllText($look, @'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type 'using System.Runtime.InteropServices; public static class D { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n); }'
[void][D]::SetProcessDPIAware()
$w = [D]::GetSystemMetrics(0); $h = [D]::GetSystemMetrics(1)
$b = New-Object Drawing.Bitmap $w, $h; $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
"fresh ${w}x$h virtual $([Windows.Forms.SystemInformation]::VirtualScreen): " + ((@(100,100),@(1000,700),@(1100,100),@(100,800),@(1500,900) | % { $x=[math]::Min($_[0],$w-1); $y=[math]::Min($_[1],$h-1); $c=$b.GetPixel($x,$y); "$x,$y=$($c.R)/$($c.G)/$($c.B)" }) -join '  ')
'@)
function Look($what) {
  Write-Host "== $what, process says $([Desktop]::Screen())"
  & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $look | Write-Host
  $f = Join-Path $Out 'x.png'; Save-Screenshot $f; $b = New-Object Drawing.Bitmap $f
  Write-Host "own $($b.Size): " (Get-Share ([Drawing.Color]::FromArgb(20, 170, 90)) 60) (Get-Share ([Drawing.Color]::FromArgb(230, 20, 120)))
  $b.Dispose()
  foreach ($p in Get-Player) { foreach ($w in [Desktop]::WindowsOf($p.Id)) { Write-Host "   $($p.Id) $([Desktop]::Path($w) -join ' < ') $([Native]::RectOf($w)) visible $([Native]::IsWindowVisible($w))" } }
}
Write-Host ([Desktop]::Screens() -join ' ')
$run = { param($file) Start-WithoutAdmin "`"$player`" run-video `"$file`" --no-tray --monitor \\.\DISPLAY1" }
foreach ($file in $image, $video) {
  Write-Host "######## $file"
  $id = & $run $file; Start-Sleep 8; [void][Desktop]::Clear(); Start-Sleep 1
  Look 'at first'
  foreach ($size in '1920x1080', '1280x720', '1024x768') {
    Write-Host "set $size : $([Desktop]::SetScreen($size))"; Start-Sleep 5; [void][Desktop]::Clear(); Start-Sleep 1; Look $size
    if ($size -eq '1920x1080') { Start-Sleep 20; Look 'later'; Stop-Process -Id $id -Force; Start-Sleep 1; $id = & $run $file; Start-Sleep 8; Look 'started there' }
  }
  Stop-Process -Id $id -Force; Start-Sleep 2; Look 'without'
}
