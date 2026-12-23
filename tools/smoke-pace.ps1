# Compares how often v1.1.1 and the new version send colors, on a real Windows.
# For a throwaway machine with admin rights only: it refuses to run unless CI is
# "true".
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-pace.ps1 -Old <v1.1.1's setup> -New <new setup> -Out <folder>
param(
  [Parameter(Mandatory)][string]$Old,
  [Parameter(Mandatory)][string]$New,
  [Parameter(Mandatory)][string]$Out
)
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }
. (Join-Path $PSScriptRoot 'smoke-common.ps1')

$Old = (Resolve-Path $Old).Path
$New = (Resolve-Path $New).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$python = (Get-Command python).Source

# The times between frames, in ms, sorted.
function Measure-Gaps($name, $arguments) {
  Stop-Everything
  Write-Text (Join-Path $data 'state.json') '{"pace":{"enabled":true,"effectId":"wave","params":{"speed":50}}}'
  $file = Join-Path $Out "$name.txt"
  $server = Start-Process $python "`"$PSScriptRoot\pace_server.py`" `"$file`"" -PassThru -WindowStyle Hidden
  try {
    Start-Sleep -Seconds 1
    [void](Start-App $exe $arguments)
    $first = Wait-For 60 { @(Read-Times $file).Count -gt 0 }
    if (-not $first) { Show-Log 'app.log'; throw "$name sent no colors" }
    Start-Sleep -Seconds 8 # starting up is over
    $skip = @(Read-Times $file).Count
    Start-Sleep -Seconds 15
    $times = @(Read-Times $file | Select-Object -Skip $skip)
  } finally {
    Stop-Everything
    Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
  }
  $gaps = @(for ($i = 1; $i -lt $times.Count; $i++) { $times[$i] - $times[$i - 1] }) | Sort-Object
  $at = { param($p) $gaps[[int][math]::Floor(($gaps.Count - 1) * $p)] }
  $rate = 1000 * $gaps.Count / ($times[-1] - $times[0])
  Write-Host ('  {0}: {1:N1} per second, ms between: least {2:N1}, 5% {3:N1}, half {4:N1}, 95% {5:N1}, most {6:N1}' -f
    $name, $rate, (& $at 0), (& $at 0.05), (& $at 0.5), (& $at 0.95), (& $at 1))
  [pscustomobject]@{ Rate = $rate; Close = & $at 0.05 }
}
function Read-Times($file) {
  if (-not (Test-Path $file)) { return }
  $stream = New-Object IO.FileStream $file, 'Open', 'Read', 'ReadWrite, Delete'
  $reader = New-Object IO.StreamReader $stream
  try { $reader.ReadToEnd() -split "`r?`n" | Where-Object { $_ } | ForEach-Object { [double]::Parse($_, [Globalization.CultureInfo]::InvariantCulture) } } finally { $reader.Close() }
}

Start-Case 'how often colors are sent'
if ((Invoke-Setup $Old '/S /currentuser') -ne 0) { throw 'v1.1.1 could not be installed' }
$before = @{ open = Measure-Gaps 'v1.1.1-open' ''; hidden = Measure-Gaps 'v1.1.1-hidden' '--minimized' }
if ((Invoke-Setup $New '/S') -ne 0) { throw 'the new version could not be installed' }
$now = @{ open = Measure-Gaps 'new-open' ''; hidden = Measure-Gaps 'new-hidden' '--minimized' }
foreach ($window in 'open', 'hidden') {
  $was, $is = $before[$window], $now[$window]
  # Motherboards garble what comes too soon. A little less is the network's doing.
  Check "window ${window}: frames don't come closer together than v1.1.1's" ($is.Close -ge $was.Close - 1.5) ('{0:N1} ms, v1.1.1 {1:N1} ms' -f $is.Close, $was.Close)
  Check "window ${window}: still fluid" ($is.Rate -ge 20) ('{0:N1} per second, v1.1.1 {1:N1}' -f $is.Rate, $was.Rate)
}
Complete-Tests $Out
