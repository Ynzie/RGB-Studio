# Downloads frame-rust's wallpaper player (2.5.1) into bin\frame-rust.
# "Build RGB Studio.bat" runs this automatically when it is missing.
# To get it again, quit RGB Studio and run:
#   powershell -ExecutionPolicy Bypass -File tools\update-wallpaper-player.ps1
# then "Build RGB Studio.bat". For another version, change the three lines below.
#
# frame-rust (GPL-3.0-only, https://github.com/aliumutidiz/frame-rust) stays a
# program of its own. Its license and notices are kept beside it.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'      # much faster downloads in Windows PowerShell
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$version = '2.5.1'
$url = 'https://github.com/aliumutidiz/frame-rust/releases/download/v2.5.1/frame-rust-v2.5.1-win64-portable.zip'
$sha256 = '931f03e4e3d58595538a6f61d12c617fbb5056b37596972105a68ae3c0d6c58c'

# Only the player itself: the .bat files run this before they stop RGB Studio.
if (Get-Process 'frame-tools' -ErrorAction SilentlyContinue) {
    throw 'Quit RGB Studio first (tray icon > Quit). If it keeps running, use an admin cmd: taskkill /f /t /im "RGB Studio.exe"'
}

$zip = Join-Path $env:TEMP "frame-rust_$version.zip"
Write-Host "Downloading the wallpaper player (frame-rust $version) ..."
Invoke-WebRequest $url -OutFile $zip -UseBasicParsing
$have = (Get-FileHash $zip -Algorithm SHA256).Hash
if ($have -ne $sha256) {
    Remove-Item $zip
    throw "The download is not the file it should be, so nothing was unpacked. Its SHA-256 is $have, not $sha256."
}

$tmp = Join-Path $env:TEMP "frame-rust_${version}_extract"
if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
Expand-Archive $zip -DestinationPath $tmp -Force

$dest = Join-Path (Split-Path -Parent $PSScriptRoot) 'bin\frame-rust'
if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
New-Item -ItemType Directory -Force -Path $dest | Out-Null
# Not frame-rust's own app. The program comes last: the build takes it for a
# sign that everything is there.
Copy-Item (Join-Path $tmp 'LICENSE') (Join-Path $dest 'LICENSE.txt')
Copy-Item (Join-Path $tmp 'THIRD_PARTY_NOTICES.txt') $dest
Copy-Item (Join-Path $tmp 'bin\libmpv-2.dll') $dest
Copy-Item (Join-Path $tmp 'bin\frame-tools.exe') $dest
Remove-Item $tmp -Recurse -Force
Remove-Item $zip

Write-Host ''
Write-Host "frame-rust $version installed to: $dest" -ForegroundColor Green
Write-Host 'Next: double-click "Build RGB Studio.bat" so the app bundles it.'
