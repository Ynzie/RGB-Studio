# Publishes a new RGB Studio version to GitHub Releases. Every installed copy
# (this PC, Kara's PC) then shows "Update available" and installs it in one click.
# Run it through "Publish Update.bat".

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'      # much faster uploads in Windows PowerShell
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
# The version is written down once, in Cargo.toml. Cargo.lock repeats it, and the
# build brings that up to date.
$cargoPath = Join-Path $root 'Cargo.toml'
$cargoText = [IO.File]::ReadAllText($cargoPath)
$lockPath = Join-Path $root 'Cargo.lock'
$lockText = [IO.File]::ReadAllText($lockPath)
$versionLine = [regex]'(?m)^version = "(\d+\.\d+\.\d+)"'
if (-not $versionLine.IsMatch($cargoText)) { throw 'Cargo.toml has no version' }
if ($cargoText -notmatch '(?m)^repository = "https://github\.com/([\w.-]+)/([\w.-]+?)(\.git)?"') { throw 'Cargo.toml has no GitHub repository url' }
$owner = $Matches[1]; $repo = $Matches[2]
$api = "https://api.github.com/repos/$owner/$repo"

# ---- GitHub key: saved encrypted for this Windows user only (never in the repo) ----
$keyFile = Join-Path $env:APPDATA 'rgb-studio\github-publish-key.txt'
function Read-Key {
  if (Test-Path $keyFile) { return (Get-Content $keyFile | ConvertTo-SecureString) }
  Write-Host ''
  Write-Host 'One-time setup: a GitHub key that can publish releases of your repo.' -ForegroundColor Cyan
  Write-Host '  1. A GitHub page opens in your browser (sign in if asked).'
  Write-Host '  2. Token name: RGB Studio publish.  Expiration: up to you (1 year is fine).'
  Write-Host "  3. Repository access: Only select repositories -> $repo"
  Write-Host '  4. Permissions -> Repository permissions -> Contents: Read and write'
  Write-Host '  5. Click Generate token, copy it, then paste it below (it stays hidden).'
  Start-Process 'https://github.com/settings/personal-access-tokens/new'
  $sec = Read-Host 'Paste the key and press Enter' -AsSecureString
  New-Item -ItemType Directory -Force -Path (Split-Path $keyFile) | Out-Null
  $sec | ConvertFrom-SecureString | Set-Content $keyFile
  return $sec
}
function Plain($sec) {
  $b = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)
  try { return [Runtime.InteropServices.Marshal]::PtrToStringBSTR($b) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($b) }
}
function Status-Code($err) {
  try { return [int]$err.Exception.Response.StatusCode } catch { return 0 }
}

$h = @{
  Authorization          = 'Bearer ' + (Plain (Read-Key))
  Accept                 = 'application/vnd.github+json'
  'X-GitHub-Api-Version' = '2022-11-28'
}
try { $repoInfo = Invoke-RestMethod $api -Headers $h }
catch {
  Remove-Item $keyFile -ErrorAction SilentlyContinue
  throw "GitHub didn't accept the key (HTTP $(Status-Code $_)). Run this again and paste a new one."
}
if (-not $repoInfo.permissions.push) {
  Remove-Item $keyFile -ErrorAction SilentlyContinue
  throw "That key can't write to $owner/$repo - it needs Contents: Read and write. Run this again with a new key."
}

# ---- Version ----
$latest = $null
try { $latest = (Invoke-RestMethod "$api/releases/latest" -Headers $h).tag_name -replace '^v', '' }
catch { if ((Status-Code $_) -ne 404) { throw } }
$cur = $versionLine.Match($cargoText).Groups[1].Value
$base = $cur
if ($latest -and ([version]$latest -gt [version]$cur)) { $base = $latest }
$p = $base.Split('.')
$next = '{0}.{1}.{2}' -f $p[0], $p[1], ([int]$p[2] + 1)
Write-Host ''
Write-Host "This PC's code is v$cur. Latest on GitHub: $(if ($latest) { "v$latest" } else { 'none yet' })."
$v = Read-Host "New version number (press Enter for $next)"
if (-not $v) { $v = $next }
if ($v -notmatch '^\d+\.\d+\.\d+$') { throw 'The version must look like 1.2.3' }
if ($latest -and ([version]$v -le [version]$latest)) { throw "v$v isn't newer than v$latest on GitHub." }
$notes = Read-Host 'What changed? (one line, or press Enter to skip)'
Write-Host ''
Write-Host 'Push your latest changes in GitHub Desktop first, so the release matches your code.' -ForegroundColor Yellow
Read-Host 'Press Enter to build and publish'

# ---- Build the installer with the new version number ----
$newText = $versionLine.Replace($cargoText, ('version = "' + $v + '"'), 1)
[IO.File]::WriteAllText($cargoPath, $newText, (New-Object Text.UTF8Encoding $false))
Write-Host "Building RGB Studio v$v (a few minutes)..."
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'build.ps1') -Installer
if ($LASTEXITCODE -ne 0) {
  [IO.File]::WriteAllText($cargoPath, $cargoText, (New-Object Text.UTF8Encoding $false))
  [IO.File]::WriteAllText($lockPath, $lockText, (New-Object Text.UTF8Encoding $false))
  throw 'The build failed - nothing was published (version number put back).'
}
$setup = Join-Path $root 'dist\RGB-Studio-Setup.exe'
if (-not (Test-Path $setup)) { throw 'dist\RGB-Studio-Setup.exe is missing after the build.' }
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
$sumFile = "$setup.sha256"
[IO.File]::WriteAllText($sumFile, "$hash  RGB-Studio-Setup.exe`n", (New-Object Text.ASCIIEncoding))

# ---- Publish: draft first, upload both files, then make it public ----
Write-Host 'Uploading to GitHub...'
$body = @{ tag_name = "v$v"; target_commitish = 'main'; name = "RGB Studio v$v"; body = $notes; draft = $true; prerelease = $false } | ConvertTo-Json
$rel = Invoke-RestMethod -Method Post "$api/releases" -Headers $h -Body $body -ContentType 'application/json'
try {
  $up = $rel.upload_url -replace '\{.*\}$', ''
  Invoke-RestMethod -Method Post "$($up)?name=RGB-Studio-Setup.exe" -Headers $h -InFile $setup -ContentType 'application/octet-stream' | Out-Null
  Invoke-RestMethod -Method Post "$($up)?name=RGB-Studio-Setup.exe.sha256" -Headers $h -InFile $sumFile -ContentType 'text/plain' | Out-Null
  Invoke-RestMethod -Method Patch "$api/releases/$($rel.id)" -Headers $h -Body (@{ draft = $false } | ConvertTo-Json) -ContentType 'application/json' | Out-Null
} catch {
  Invoke-RestMethod -Method Delete "$api/releases/$($rel.id)" -Headers $h -ErrorAction SilentlyContinue | Out-Null
  throw "Upload failed - the half-made release was removed. ($($_.Exception.Message))"
}

Write-Host ''
Write-Host "Published RGB Studio v$v." -ForegroundColor Green
Write-Host 'Installed copies will offer it within a few hours (or Settings > Updates > Check now).'
Write-Host "In GitHub Desktop, commit the version change (Cargo.toml, Cargo.lock) as 'v$v' and push."
$ans = Read-Host 'Install this version on THIS PC now? (y/N)'
if ($ans -match '^[yY]') { Start-Process $setup }
