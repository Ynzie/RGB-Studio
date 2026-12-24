# Builds RGB Studio. Needs no admin rights and works in Windows PowerShell 5.1.
#   tools\build.ps1             -> dist\win-unpacked\RGB Studio.exe
#   tools\build.ps1 -Installer  -> also dist\RGB-Studio-Setup.exe (for other PCs)
#   tools\build.ps1 -Check      -> only looks for the tools it needs
# Ends with 2 if a tool is missing, and says how to get it.
#
# The last four switches are for testing the installer on another system, where
# there is no OpenRGB and no wallpaper player, and Microsoft's download may be
# out of reach.
param(
  [switch]$Installer,
  [switch]$Check,
  [string]$Target,
  [switch]$WithoutOpenRGB,
  [switch]$WithoutPlayer,
  [string]$WebView2Setup
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'      # much faster downloads in Windows PowerShell

# The installer's template belongs to this version; app\installer\hooks.nsh was
# written for it. Compare the templates before raising it.
$TauriCli = '2.13.1'

$root = Split-Path -Parent $PSScriptRoot
$onWindows = $env:OS -eq 'Windows_NT'
$dist = Join-Path $root 'dist'
$app = Join-Path $dist 'win-unpacked'

function Stop-Missing($what, $command) {
  Write-Host ''
  Write-Host $what -ForegroundColor Yellow
  Write-Host 'Run this in a terminal, then try again:'
  Write-Host ''
  Write-Host "  $command"
  Write-Host ''
  exit 2
}

function Invoke-Tool($name, [string[]]$arguments) {
  & $name @arguments
  if ($LASTEXITCODE -ne 0) { throw "$name $($arguments[0]) failed ($LASTEXITCODE)." }
}

# ---- The tools ----
function Test-Tools {
  # Rust's installer puts this into PATH, but not for windows that are open.
  if ($onWindows -and -not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $env:PATH = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' + $env:PATH
  }
  if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -or -not (Get-Command rustc -ErrorAction SilentlyContinue)) {
    Stop-Missing 'Rust is missing.' 'winget install --id Rustlang.Rustup -e'
  }
  $about = (& rustc -vV) -join "`n"
  if ($LASTEXITCODE -ne 0) { Stop-Missing 'Rust is not set up yet.' 'rustup default stable-msvc' }
  $have = [regex]::Match($about, '(?m)^release: (\d+\.\d+)').Groups[1].Value
  $need = [regex]::Match([IO.File]::ReadAllText((Join-Path $root 'Cargo.toml')), '(?m)^rust-version = "(\d+\.\d+)').Groups[1].Value
  if ([version]$have -lt [version]$need) { Stop-Missing "Rust $have is too old, $need or newer is needed." 'rustup update stable' }

  if ($onWindows) {
    if (-not $Target -and $about -notmatch '(?m)^host: .*-msvc\s*$') {
      Stop-Missing "This Rust doesn't build with Microsoft's tools." 'rustup default stable-msvc'
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $tools = $null
    if (Test-Path $vswhere) {
      $tools = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    if (-not $tools) {
      Stop-Missing "Microsoft's C++ Build Tools are missing (a few GB)." 'winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"'
    }
  }

  if ($Installer) {
    $version = ''
    if (Get-Command cargo-tauri -ErrorAction SilentlyContinue) { $version = (& cargo tauri --version) -join '' }
    if ($version -ne "tauri-cli $TauriCli") {
      Write-Host "Installing the Tauri command line tool $TauriCli, which makes the installer (once, some minutes)..."
      & cargo install tauri-cli --version $TauriCli --locked
      if ($LASTEXITCODE -ne 0) { Stop-Missing "The Tauri command line tool couldn't be installed." "cargo install tauri-cli --version $TauriCli --locked" }
    }
  }
}

# ---- The files beside the exe ----
# Without what the drivers write there, and without older versions of OpenRGB,
# which tools\update-openrgb.ps1 keeps as bin\OpenRGB.<something>.
function Copy-Resources($name) {
  $from = Join-Path $root $name
  $skipFolder = '^(__pycache__|OpenRGB\..*)$'
  $skipFile = '(\.log|\.log\.old|\.pyc|^Thumbs\.db|^desktop\.ini)$'
  foreach ($file in Get-ChildItem $from -Recurse -File -Force) {
    $path = $file.FullName.Substring($from.Length + 1)
    $folders = @($path -split '[\\/]' | Select-Object -SkipLast 1)
    if ($folders -match $skipFolder -or $file.Name -match $skipFile) { continue }
    $to = Join-Path (Join-Path (Join-Path $app 'resources') $name) $path
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $to) | Out-Null
    Copy-Item -LiteralPath $file.FullName -Destination $to
  }
}

# ---- Microsoft's small WebView2 installer, for PCs without WebView2 ----
function Get-WebView2Setup {
  $to = Join-Path $dist 'MicrosoftEdgeWebview2Setup.exe'
  if ($WebView2Setup) {
    Copy-Item -LiteralPath $WebView2Setup -Destination $to -Force
    return
  }
  Write-Host 'Downloading the WebView2 installer from Microsoft...'
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  Invoke-WebRequest 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $to -UseBasicParsing
  # It will run with admin rights on other PCs.
  $signature = Get-AuthenticodeSignature -LiteralPath $to
  if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
    Remove-Item -LiteralPath $to -Force
    throw "The WebView2 installer isn't signed by Microsoft ($($signature.Status))."
  }
}

Test-Tools
if ($Check) { exit 0 }

$started = Get-Date
Set-Location $root

# Earlier versions had the personal keys in src\.
$oldConfig = Join-Path $root 'src\local-config.json'
$config = Join-Path $root 'app\local-config.json'
if ((Test-Path $oldConfig) -and -not (Test-Path $config)) {
  Move-Item $oldConfig $config
  Write-Host 'Moved src\local-config.json to app\local-config.json.'
}

$openRGB = Test-Path (Join-Path $root 'bin\OpenRGB\OpenRGB.exe')
if (-not $openRGB) {
  $missing = 'bin\OpenRGB\OpenRGB.exe is missing. tools\update-openrgb.ps1 downloads it.'
  if ($Installer -and -not $WithoutOpenRGB) { throw $missing }
  Write-Warning $missing
}
& (Join-Path $PSScriptRoot 'update-wallpaper-player.ps1') -Check
if ($LASTEXITCODE -ne 0) {
  $missing = 'The wallpaper player in bin\frame-rust is missing, not complete or another version. tools\update-wallpaper-player.ps1 downloads it.'
  if ($Installer -and -not $WithoutPlayer) { throw $missing }
  Write-Warning $missing
}

# The page is always built into the exe (custom-protocol in app\Cargo.toml).
$build = @('build', '--release', '-p', 'rgb-studio')
# On its own, as only this one needs the switch: with it Microsoft's C runtime is a
# part of the exe, because not every PC has it. For the app, Tauri sees to that.
$helper = @('rustc', '--release', '-p', 'rgb-steam', '--bin', 'rgb-steam')
if ($Target) { $build += '--target', $Target; $helper += '--target', $Target }
Invoke-Tool cargo $build
Invoke-Tool cargo ($helper + '--' + '-C' + 'target-feature=+crt-static')
$metadata = (& cargo metadata --no-deps --format-version 1) -join '' | ConvertFrom-Json
$out = $metadata.target_directory
if ($Target) { $out = Join-Path $out $Target }
$out = Join-Path $out 'release'
$exe = Join-Path $out 'rgb-studio.exe'

if (Test-Path $app) {
  try { Remove-Item $app -Recurse -Force }
  catch { throw "dist\win-unpacked is in use. Quit RGB Studio (tray icon > Quit) and try again. ($($_.Exception.Message))" }
}
New-Item -ItemType Directory -Force -Path $app | Out-Null
Copy-Item $exe (Join-Path $app 'RGB Studio.exe')
if ($Target -like '*-gnu') { Copy-Item (Join-Path $out 'WebView2Loader.dll') $app } # Microsoft's tools build it in
foreach ($name in 'bin', 'kraken', 'peripherals') { Copy-Resources $name }
Copy-Item (Join-Path $out 'rgb-steam.exe') (Join-Path $app (Join-Path 'resources' 'bin'))
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $app (Join-Path 'resources' 'LICENSE.txt'))
Copy-Item (Join-Path $root 'crates\core\src\openrgb\LICENSE-openrgb-sdk') (Join-Path $app (Join-Path 'resources' 'LICENSE-openrgb-sdk.txt'))

if ($Installer) {
  $setup = Join-Path $dist 'RGB-Studio-Setup.exe'
  foreach ($old in $setup, "$setup.sha256") { if (Test-Path $old) { Remove-Item $old -Force } }
  Get-WebView2Setup
  Copy-Item $exe (Join-Path $out 'RGB Studio.exe') -Force # the name the bundler looks for
  $made = Join-Path $out (Join-Path 'bundle' 'nsis')
  if (Test-Path $made) { Remove-Item $made -Recurse -Force }
  $bundle = @('tauri', 'bundle', '--ci', '--bundles', 'nsis', '--no-binary-patching', '--config', (Join-Path 'installer' 'resources.json'))
  if ($Target) { $bundle += '--target', $Target }
  Push-Location (Join-Path $root 'app')
  try { Invoke-Tool cargo $bundle } finally { Pop-Location }
  Copy-Item (Get-ChildItem $made -Filter '*-setup.exe' | Select-Object -First 1).FullName $setup
}

Write-Host ''
Write-Host "Built in $([int]((Get-Date) - $started).TotalSeconds) s"
