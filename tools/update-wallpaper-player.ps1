# Downloads frame-rust's wallpaper player (3.1.0) into bin\frame-rust.
# "Build RGB Studio.bat" runs this with -IfNeeded, which does nothing if exactly
# this version is there. With -Check it only looks for it, and ends with 1 if it
# isn't. To get it again, quit RGB Studio and run:
#   powershell -ExecutionPolicy Bypass -File tools\update-wallpaper-player.ps1
# then "Build RGB Studio.bat". For another version, change the four lines below.
#
# frame-rust (GPL-3.0-only, https://github.com/aliumutidiz/frame-rust) stays a
# program of its own. Its license and notices are kept beside it.
param([switch]$IfNeeded, [switch]$Check)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'      # much faster downloads in Windows PowerShell
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$version = '3.1.0'
$url = 'https://github.com/aliumutidiz/frame-rust/releases/download/v3.1.0/frame-rust-v3.1.0-win64-portable.zip'
$sha256 = 'ba1378462a49449f727b52fac527d88e9f6961acb75b983399a10d569c7d6580'
# Of frame-tools.exe itself, which doesn't say its version.
$program = 'd2ee4573486f0775164345a4509f37d3f1e110528463ba245a50e957d3ac9a93'

$dest = Join-Path (Split-Path -Parent $PSScriptRoot) 'bin\frame-rust'
$exe = Join-Path $dest 'frame-tools.exe'
if ($IfNeeded -or $Check) {
    $missing = 'frame-tools.exe', 'libmpv-2.dll', 'LICENSE.txt', 'THIRD_PARTY_NOTICES.txt' | Where-Object { -not (Test-Path -LiteralPath (Join-Path $dest $_)) }
    $there = -not $missing -and (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -eq $program
    if ($there) { exit 0 }
    if ($Check) { exit 1 }
}

# Only a player from this folder is in the way: the .bat files run this before
# they stop RGB Studio, which has its own copy.
if (Get-Process 'frame-tools' -ErrorAction SilentlyContinue | Where-Object { -not $_.Path -or $_.Path -eq $exe }) {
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

$have = (Get-FileHash (Join-Path $tmp 'bin\frame-tools.exe') -Algorithm SHA256).Hash
if ($have -ne $program) { throw "frame-tools.exe in it has the SHA-256 $have, not $program." }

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
