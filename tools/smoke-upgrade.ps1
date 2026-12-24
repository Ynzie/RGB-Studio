# Installs the new version over the real v1.1.1 on a real Windows, in every way
# that v1.1.1 can be installed, and over v1.4.1, and checks what comes of it. For a
# throwaway machine with admin rights only: it refuses to run unless CI is "true".
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-upgrade.ps1 `
#     -Old <v1.1.1's setup> -Last <v1.4.1's setup> -New <new setup> -Files <dist\win-unpacked> -Out <folder for pictures and logs>
#
# tools/test-installer.sh has more cases, but under Wine and without a window.
param(
  [Parameter(Mandatory)][string]$Old,
  [Parameter(Mandatory)][string]$Last,
  [Parameter(Mandatory)][string]$New,
  [Parameter(Mandatory)][string]$Files,
  [Parameter(Mandatory)][string]$Out,
  [string[]]$Only
)
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }
. (Join-Path $PSScriptRoot 'smoke-common.ps1')
. (Join-Path $PSScriptRoot 'smoke-desktop.ps1')

$Old = (Resolve-Path $Old).Path
$Last = (Resolve-Path $Last).Path
$New = (Resolve-Path $New).Path
$Files = (Resolve-Path $Files).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$newFiles = @(Get-ChildItem $Files -Recurse -File | ForEach-Object { $_.FullName.Substring($Files.Length + 1) })
$helperFile = 'resources\bin\rgb-steam.exe'
# With letters beyond ASCII and an apostrophe. (This file is read as ANSI.)
$oddFolder = "C:\Pat's Apps & Gr$([char]0xF6)$([char]0xDF)e\RGB Studio"

$layout = '{"elements":[{"type":"gauge","metric":"liquid","x":320,"y":320,"size":270,"color":"#7c5cff","max":60},' +
  '{"type":"text","text":"CAF\u00c9 25\u00b0","x":320,"y":440,"size":47,"color":"#7c5cff"}]}'
$macros = '[{"id":"m1","name":"Quick build","steps":[{"t":"key","code":4,"down":true},{"t":"delay","ms":20},{"t":"key","code":4,"down":false}]}]'
$profiles = '{"Night":{"some-device":{"enabled":true,"effectId":"static"}}}'
$backup = '{"device":"Demo Mouse","sectors":[1,2,3]}'
$ledCounts = '{"demo-board":{"JRAINBOW2":39}}'
$ledTypes = '{"demo-board":{"JRAINBOW2":{"format":"rgbw","physical":29}}}'

# A machine without RGB Studio.
function Reset-Machine {
  Stop-Everything
  # What a case that went wrong has left.
  foreach ($entry in Get-Entries) {
    $parts = [regex]::Match($entry.Uninstall, '^"([^"]+)"\s*(.*)$')
    if (Test-Path -LiteralPath $parts.Groups[1].Value) { [void](Invoke-Setup $parts.Groups[1].Value "$($parts.Groups[2].Value) /S") }
  }
  [void](Wait-For 30 { -not (Get-Entries) })
  if (Get-Entries) { throw "RGB Studio is still installed: $(Get-Entries | Out-String)" }
  if (Get-Task) { Unregister-ScheduledTask -TaskName 'RGB Studio' -Confirm:$false }
  foreach ($folder in $data, $ownFolder, "$env:ProgramFiles\RGB Studio", $oddFolder, "$env:LOCALAPPDATA\com.anthony.rgbstudio", "$env:LOCALAPPDATA\rgb-studio") {
    if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
  }
}

# What the user has set up, besides the app.
function Write-UserData([bool]$atLogon) {
  Write-Text (Join-Path $data 'settings.json') ('{"theme":"kara","autoStart":' + "$atLogon".ToLower() + ',"smokeTest":{"kept":[1,"two"]},"periphMacros":' + $macros + '}')
  Write-Text (Join-Path $data 'profiles.json') $profiles
  Write-Text (Join-Path $data 'peripheral-backups\demo-mouse.json') $backup
  Write-Text (Join-Path $data 'zones.json') $ledCounts
  Write-Text (Join-Path $data 'zonefmt.json') $ledTypes
}
function Test-UserData {
  $settings = Read-Json 'settings.json'
  Check 'settings.json: keeps its keys, also unknown ones' `
    ($settings.theme -eq 'kara' -and ($settings.smokeTest | ConvertTo-Json -Compress) -ceq '{"kept":[1,"two"]}' -and (ConvertTo-Json $settings.periphMacros -Compress -Depth 5) -ceq $macros) `
    "theme $($settings.theme), smokeTest $($settings.smokeTest | ConvertTo-Json -Compress), $(@($settings.periphMacros).Count) macro"
  $counts = (Read-Json 'zones.json').'demo-board'.JRAINBOW2
  $type = (Read-Json 'zonefmt.json').'demo-board'.JRAINBOW2
  Check 'LED counts and types of the headers: kept' ($counts -eq 39 -and $type.format -eq 'rgbw' -and $type.physical -eq 29) "$counts slots, $($type.physical) $($type.format)"
  Check 'profiles and mouse backups: unchanged' `
    ((Get-Content (Join-Path $data 'profiles.json') -Raw) -ceq $profiles -and (Get-Content (Join-Path $data 'peripheral-backups\demo-mouse.json') -Raw) -ceq $backup)
}

# What a page says while it may still be loading: then there is nobody to ask.
function Read-Early($page, $script) { try { Invoke-Page $page $script } catch { "$_" } }
# Starts v1.1.1 with a debugging port and returns its page.
function Open-OldPage($exe) {
  [void](Start-App $exe '--remote-debugging-port=9333')
  $page = Open-Page 9333 'file:///*index.html*' 90
  if (-not $page) { throw "v1.1.1's page didn't open" }
  # It has its address before it is loaded, and no storage until then.
  if (-not (Wait-For 60 { (Read-Early $page "localStorage.length >= 0 && document.readyState === 'complete'") -eq 'true' })) { throw "v1.1.1's page didn't load: $(Read-Early $page '[location.href, document.readyState]')" }
  $page
}
# Installs v1.1.1 and lets it run once: it makes its scheduled task and stores the
# overlay's layout in its browser storage itself.
function Install-Old($arguments, $folder, [bool]$atLogon) {
  $code = Invoke-Setup $Old $arguments
  $exe = Join-Path $folder 'RGB Studio.exe'
  Check 'v1.1.1 is installed' ($code -eq 0 -and (Test-Path -LiteralPath (Join-Path $folder 'resources\app.asar'))) "exit code $code, $((Get-Item -LiteralPath $exe).VersionInfo.ProductVersion) in $folder, $setupSeconds s"
  Write-UserData $atLogon
  $page = Open-OldPage $exe
  $stored = Invoke-Page $page "(localStorage.setItem('lcdOverlayLayout.v1', '$layout'), JSON.parse(localStorage.getItem('lcdOverlayLayout.v1')).elements.length)"
  Close-Page $page
  # Chromium writes it to the disk some seconds later.
  $written = Wait-For 60 {
    Get-ChildItem (Join-Path $data 'Local Storage\leveldb') -Filter '*.log' -ErrorAction SilentlyContinue |
      Where-Object { [Text.Encoding]::ASCII.GetString((Read-Shared $_.FullName)) -match 'lcdOverlayLayout' }
  }
  Check 'v1.1.1 has stored an overlay layout' ($stored -eq '2' -and $written) "$stored elements, in $($written.Name)"
  $task = Wait-For 60 { Get-Task }
  Check 'v1.1.1 has made its scheduled task' ($task.Actions[0].Execute -eq $exe) $task.Actions[0].Execute
  Show-Memory 'v1.1.1, window open' (Get-MainApp $exe).ProcessId
}
function Read-Shared($file) {
  $stream = New-Object IO.FileStream $file, 'Open', 'Read', 'ReadWrite, Delete'
  $bytes = New-Object IO.MemoryStream
  try { $stream.CopyTo($bytes); , $bytes.ToArray() } finally { $stream.Close() }
}

# The files in the folder that aren't as they were built, or aren't there.
function Get-Different($folder) {
  @($newFiles | Where-Object { -not (Test-Path -LiteralPath (Join-Path $folder $_)) -or (Get-FileHash -LiteralPath (Join-Path $folder $_)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Files $_)).Hash })
}

# The new version is whole, alone, running and set up for its place.
function Test-New($folder, $hive, [bool]$atLogon, [int]$logBefore, [string]$desktop = 'one', [switch]$OldFilesStay, $more = $null) {
  $exe = Join-Path $folder 'RGB Studio.exe'
  Check "exe is $version" ((Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -eq $version) (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
  $different = @(Get-Different $folder)
  Check 'every file is there as it was built' ($different.Count -eq 0) $(if ($different) { $different -join ', ' } else { "$($newFiles.Count) files" })
  $helper = Get-Item -LiteralPath (Join-Path $folder $helperFile) -ErrorAction SilentlyContinue
  Check 'the helper for Steam is there' ($helper.Length -gt 0) "$($helper.Length) bytes"
  $others = @(Get-ChildItem -LiteralPath $folder -Recurse -File | ForEach-Object { $_.FullName.Substring($folder.Length + 1) } | Where-Object { $newFiles -notcontains $_ -and $_ -ne 'uninstall.exe' })
  if ($OldFilesStay) { Note "$($others.Count) files of v1.1.1 stay, as its uninstaller was missing" }
  else { Check 'no file of the version before is left in the folder' ($others.Count -eq 0) $(if ($others) { $others -join ', ' } else { 'none' }) }

  $entries = @(Get-Entries)
  Check "one entry in Windows' list of apps, in $hive" ($entries.Count -eq 1 -and $entries[0].Hive -eq $hive -and $entries[0].Version -eq $version -and $entries[0].Uninstall -eq "`"$folder\uninstall.exe`"") `
    ($entries | ForEach-Object { "$($_.Hive) $($_.Version) $($_.Uninstall)" })
  $oldKeys = @('HKCU', 'HKLM' | ForEach-Object { "${_}:\Software\$oldGuid"; "${_}:\$uninstall\$oldGuid" } | Where-Object { Test-Path $_ })
  Check "no key of v1.1.1's installer is left" ($oldKeys.Count -eq 0) ($oldKeys -join ', ')

  foreach ($place in 'Start menu', 'desktop') {
    $links = @(Get-Links $place)
    if ($place -eq 'desktop' -and $desktop -eq 'none') { Check 'the deleted desktop shortcut stays away' ($links.Count -eq 0) $links.Path; continue }
    Check "exactly one $place shortcut, for the new exe" ($links.Count -eq 1 -and $links[0].Target -eq $exe) ($links | ForEach-Object { "$($_.Path) to $($_.Target)" })
    Check "$place shortcut: AppUserModelID" ($links.Count -eq 1 -and $links[0].AppId -eq 'com.anthony.rgbstudio') $links.AppId
  }

  $app = Wait-For 30 { Get-MainApp $exe }
  Check 'the new exe is running' $app $app.ExecutablePath
  if (-not $app) { return }
  Check 'as admin' ([Native]::IsElevated($app.ProcessId)) "process $($app.ProcessId)"
  Check 'only one' (@(Get-App).Count -eq 1) "$(@(Get-App).Count) process(es)"
  $window = Wait-For 60 { Get-VisibleWindow $app.ProcessId }
  Check 'its window is open' $window $(if ($window) { "$([Native]::RectOf($window)), $([math]::Round(((Get-Date) - $app.CreationDate).TotalSeconds, 1)) s after the start at the latest" })
  Check 'the page has its WebView2' (Wait-For 30 { Get-WebViews $app.ProcessId }) "$(@(Get-WebViews $app.ProcessId).Count) processes"
  [void](Wait-For 90 { $lines = @(Read-Log 'app.log' | Select-Object -Skip $logBefore); $lines -match ' logon task:' -and $lines -match ' (connected|connect failed):' })
  Test-Task $exe $atLogon
  Check 'its OpenRGB is running' (Get-Process 'OpenRGB' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $folder 'resources\bin\OpenRGB\OpenRGB.exe') }) (Get-Process 'OpenRGB' -ErrorAction SilentlyContinue).Path
  Test-UserData
  Test-AppLog $logBefore $more
  if ($window) { Test-Colors 'it' $window }
  Save-Screenshot (Join-Path $Out "$case.png")
}
# ---- The wallpaper player in an update ----
# What a running player holds.
$heldFiles = 'resources\bin\frame-rust\frame-tools.exe', 'resources\bin\frame-rust\libmpv-2.dll'
# RGB Studio's own players that show something.
function Wait-OwnPlayer { Wait-For 90 { Get-Player | Where-Object { $_.Path -eq $player -and (Get-WallpaperWindow $_.Id) } } }
function Test-Writable($file) { try { [IO.File]::Open($file, 'Open', 'ReadWrite', 'ReadWrite, Delete').Close(); $true } catch { $false } }
# The setup is put over the same version here, so a file that it couldn't replace
# would look like a new one. This makes the player's files those of an older
# version, with something at their end and another time, and lets it play again.
function Set-OldPlayer {
  $exe = Join-Path $ownFolder 'RGB Studio.exe'
  Stop-Process -Id (Get-MainApp $exe).ProcessId -Force
  foreach ($file in $heldFiles | ForEach-Object { Join-Path $ownFolder $_ }) {
    if (-not (Wait-For 20 { Test-Writable $file })) { throw "$file is still in use" }
    $stream = [IO.File]::Open($file, 'Append')
    $stream.Write([byte[]](1..16), 0, 16)
    $stream.Close()
    (Get-Item -LiteralPath $file).LastWriteTime = [datetime]'2020-01-01'
  }
  [void](Start-App $exe)
  $plays = Wait-OwnPlayer
  $old = @(Get-Different $ownFolder)
  $free = @($heldFiles | Where-Object { Test-Writable (Join-Path $ownFolder $_) })
  Check 'the player of an older version plays, and nothing can write to its files' `
    (@($plays).Count -eq 1 -and "$($old | Sort-Object)" -eq "$heldFiles" -and $free.Count -eq 0) "process $($plays.Id), older: $($old -join ', '), can be written to: $(if ($free) { $free -join ', ' } else { 'none' })"
  $plays
}
# So that the checks after an update mean something: with a player that the setup
# doesn't close, they have to find the old files. This one has the very same files
# under other names, so it isn't in RGB Studio's folder and goes on.
function Test-HeldPlayer($video) {
  $elsewhere = Join-Path $env:PUBLIC 'held player'
  New-Item -ItemType Directory -Force -Path $elsewhere | Out-Null
  foreach ($file in $heldFiles) { New-Item -ItemType HardLink -Path (Join-Path $elsewhere (Split-Path -Leaf $file)) -Value (Join-Path $ownFolder $file) | Out-Null }
  $id = Start-WithoutAdmin "`"$elsewhere\frame-tools.exe`" run-video `"$video`" --no-tray --monitor \\.\DISPLAY1"
  $shows = Wait-For 30 { Get-WallpaperWindow $id }
  $lines = @(Read-Log 'install.log').Count
  $code = Invoke-Setup $New '/S --force-run'
  $said = @(Read-Log 'install.log' | Select-Object -Skip $lines)
  $old = @(Get-Different $ownFolder)
  Check 'a player that is not closed: its old files stay, and are found' ($shows -and (Get-Process -Id $id -ErrorAction SilentlyContinue) -and "$($old | Sort-Object)" -eq "$heldFiles") "process $id, older: $($old -join ', ')"
  Check 'a player that is not closed: the installer says that it failed, and why' ($code -ne 0 -and $said -match "couldn't be copied: resources\\bin$" -and -not ($said -match ' installed, ')) "exit code $code, $($said -match 'player|frame-tools|copied' -join ' / ')"
  Stop-Process -Id $id -Force
  [void](Wait-For 20 { -not (Get-Process -Id $id -ErrorAction SilentlyContinue) })
  Remove-Item -LiteralPath $elsewhere -Recurse -Force
}
function Test-Overlay {
  $settings = Read-Json 'settings.json'
  $expected = $layout | ConvertFrom-Json | ConvertTo-Json -Compress -Depth 5
  $have = if ($settings.lcdOverlay) { $settings.lcdOverlay | ConvertTo-Json -Compress -Depth 5 }
  Check 'settings.json: has the overlay layout from v1.1.1' ($have -ceq $expected -and $settings.electronImported -eq $true) $have
}

function Update-ToNew {
  $before = @(Read-Log 'app.log').Count
  $code = Invoke-Setup $New '/S --force-run'
  Check 'the new installer ended well' ($code -eq 0) "exit code $code, $setupSeconds s"
  $before
}
function Complete-Case {
  Write-Host '  install.log:'
  Show-Log 'install.log'
  Write-Host '  app.log:'
  Show-Log 'app.log'
  foreach ($log in 'install.log', 'app.log') {
    if (Test-Path (Join-Path $data $log)) { Copy-Item (Join-Path $data $log) (Join-Path $Out "$case-$log") }
  }
}

$cases = [ordered]@{
  'per-user' = {
    # v1.1.1 keeps running, with its helpers: the installer has to close it.
    Install-Old '/S /currentuser' $ownFolder $true
    $old = Get-MainApp (Join-Path $ownFolder 'RGB Studio.exe')
    Check 'v1.1.1 is running when the update starts' ($old -and @(Get-App).Count -gt 1) "$(@(Get-App).Count) processes, the first is $($old.ProcessId)"
    $before = Update-ToNew
    Test-New $ownFolder 'HKCU' $true $before
    Test-Overlay
    Test-Uninstall $ownFolder
  }
  'all-users' = {
    $folder = "$env:ProgramFiles\RGB Studio"
    Install-Old '/S /allusers' $folder $true
    Stop-Everything
    $before = Update-ToNew
    Test-New $folder 'HKLM' $true $before
    Test-Overlay
    Check 'nothing in the folder for one user' (-not (Test-Path $ownFolder))
    Test-Uninstall $folder
  }
  'custom-folder' = {
    # Without "Start with Windows", and the user has deleted the desktop shortcut.
    Install-Old "/S /currentuser /D=$oddFolder" $oddFolder $false
    Stop-Everything
    $links = @(Get-Links 'desktop')
    Check 'v1.1.1 had a desktop shortcut to delete' ($links.Count -eq 1) $links.Path
    $links | ForEach-Object { Remove-Item -LiteralPath $_.Path }
    $before = Update-ToNew
    Test-New $oddFolder 'HKCU' $false $before -desktop 'none'
    Test-Overlay
    Check 'nothing in the usual folder' (-not (Test-Path $ownFolder))
    Test-Uninstall $oddFolder
  }
  'no-uninstaller' = {
    Install-Old '/S /currentuser' $ownFolder $true
    Stop-Everything
    Remove-Item (Join-Path $ownFolder 'Uninstall RGB Studio.exe')
    $before = Update-ToNew
    Test-New $ownFolder 'HKCU' $true $before -OldFilesStay
    Test-Overlay
    # What is left of v1.1.1 isn't ours to delete, so it isn't looked at here.
    [void](Invoke-Setup (Join-Path $ownFolder 'uninstall.exe') '/S')
    Check 'uninstall: the scheduled task is gone' (Wait-For 60 { -not (Get-Task) }) (Get-Task).TaskName
    Check 'uninstall: the entry is gone' (Wait-For 30 { -not (Get-Entries) }) (Get-Entries | Out-String)
    Check 'uninstall: the new exe is gone' (-not (Test-Path (Join-Path $ownFolder 'RGB Studio.exe')))
    Check 'uninstall: the user''s data stays' (Test-Path (Join-Path $data 'settings.json')) ((Get-ChildItem $data -Name) -join ', ')
  }
  'first-install-and-update' = {
    Write-UserData $true
    $before = Update-ToNew
    Test-New $ownFolder 'HKCU' $true $before
    Note 'and now over itself, while it is running'
    $first = Get-MainApp (Join-Path $ownFolder 'RGB Studio.exe')
    $before = Update-ToNew
    Test-New $ownFolder 'HKCU' $true $before
    $second = Get-MainApp (Join-Path $ownFolder 'RGB Studio.exe')
    Check 'the app was started anew' ($second -and $second.ProcessId -ne $first.ProcessId) "process $($first.ProcessId), then $($second.ProcessId)"
    Test-Uninstall $ownFolder
  }
  'going-back' = {
    # Someone who doesn't like the new version uninstalls it and gets the old one.
    Install-Old '/S /currentuser' $ownFolder $true
    Stop-Everything
    $before = Update-ToNew
    Test-New $ownFolder 'HKCU' $true $before
    Test-Overlay
    Test-Uninstall $ownFolder
    $exe = Join-Path $ownFolder 'RGB Studio.exe'
    $code = Invoke-Setup $Old '/S /currentuser'
    $entries = @(Get-Entries)
    Check 'back: one entry in Windows'' list of apps, of v1.1.1' ($code -eq 0 -and $entries.Count -eq 1 -and $entries[0].Hive -eq 'HKCU' -and $entries[0].Version -like '1.1*') `
      "exit code $code, $($entries | ForEach-Object { "$($_.Hive) $($_.Version) $($_.Uninstall)" })"
    $before = @(Read-Log 'app.log').Count
    $page = Open-OldPage $exe
    $app = Get-MainApp $exe
    Check 'back: v1.1.1 runs, with its window' ($app -and (Wait-For 60 { Get-VisibleWindow $app.ProcessId })) "$((Get-Item $exe).VersionInfo.ProductVersion), $(@(Get-App).Count) processes"
    [void](Wait-For 90 { @(Read-Log 'app.log' | Select-Object -Skip $before) -match ' connected:' })
    [void](Wait-For 30 { (Invoke-Page $page "document.querySelector('#connLabel').textContent") -match 'Connected' })
    $label = Invoke-Page $page "document.querySelector('#connLabel').textContent"
    Check 'back: its page is connected' ($label -match 'Connected') $label
    # As v1.1.1 itself has them, and then in the files.
    $answer = Invoke-Page $page 'window.rgb.getSettings()'
    $settings = $answer | ConvertFrom-Json
    Check 'back: v1.1.1 has the settings' ($settings.theme -eq 'kara' -and $settings.autoStart -eq $true -and (ConvertTo-Json $settings.periphMacros -Compress -Depth 5) -ceq $macros) $answer
    $answer = Invoke-Page $page 'window.rgb.loadProfiles()'
    Check 'back: v1.1.1 has the profile' ($answer -match '"Night"') $answer
    Test-UserData
    $answer = Invoke-Page $page "localStorage.getItem('lcdOverlayLayout.v1')"
    $have = if ($answer) { $answer | ConvertFrom-Json }
    $expected = $layout | ConvertFrom-Json | ConvertTo-Json -Compress -Depth 5
    Check 'back: v1.1.1 has its overlay layout' ($have -and ($have | ConvertFrom-Json | ConvertTo-Json -Compress -Depth 5) -ceq $expected) $have
    Close-Page $page
    $task = Wait-For 60 { Get-Task }
    Check 'back: v1.1.1 has its scheduled task' ($task.Actions[0].Execute -eq $exe) $task.Actions[0].Execute
    foreach ($place in 'Start menu', 'desktop') {
      $links = @(Get-Links $place)
      Check "back: exactly one $place shortcut" ($links.Count -eq 1 -and $links[0].Target -eq $exe) ($links | ForEach-Object { "$($_.Path) to $($_.Target)" })
    }
  }
  'a wallpaper plays' = {
    Write-UserData $true
    $video = Join-Path $env:PUBLIC 'Videos\wallpaper.avi'
    New-Video $video ([Drawing.Color]::FromArgb(20, 170, 90))
    $settings = Read-Json 'settings.json'
    $settings | Add-Member wallpapers @{ own = @($video); monitors = @{ [Desktop]::MonitorId() = $video } }
    Write-Text (Join-Path $data 'settings.json') ($settings | ConvertTo-Json -Depth 6)
    # What the browsers of web wallpapers would have stored.
    $stored = Join-Path $env:LOCALAPPDATA 'rgb-studio\wallpaper-0123456789abcdef'
    Write-Text (Join-Path $stored 'EBWebView\Local State') '{}'
    # Another program with the same name.
    $other = Join-Path $env:PUBLIC 'other player\frame-tools.exe'
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $other) | Out-Null
    Copy-Item "$env:SystemRoot\System32\PING.EXE" $other
    $other = Start-Process $other '-n 3000 127.0.0.1' -PassThru -WindowStyle Hidden
    Stop-Desktop
    [void](Start-Desktop)
    $lines = 'wallpaper player started on \S+: Video$|log of the wallpaper player on \S+: wallpaper-[0-9a-f]{16}$'

    [void](Update-ToNew)
    $first = Wait-OwnPlayer
    Check 'the wallpaper plays' (@($first).Count -eq 1) "process $($first.Id)"
    [void](Set-OldPlayer)
    Test-HeldPlayer $video
    $first = Wait-OwnPlayer
    Check 'after an update that failed: the wallpaper plays' (@($first).Count -eq 1) "process $($first.Id)"
    $before = Update-ToNew
    Check 'after the update: the player of before is gone' (-not (Get-Process -Id $first.Id -ErrorAction SilentlyContinue)) "process $($first.Id)"
    $second = Wait-OwnPlayer
    Check 'after the update: the wallpaper plays again' (@($second).Count -eq 1) "process $($second.Id)"
    Check 'the other program goes on' (Get-Process -Id $other.Id -ErrorAction SilentlyContinue) "process $($other.Id)"
    Check 'install.log: tells of it' ((Read-Log 'install.log') -match 'a frame-tools.exe of another program goes on') ((Read-Log 'install.log') -match 'frame-tools|player')
    Test-New $ownFolder 'HKCU' $true $before -more $lines

    # Players that nothing ends: not even RGB Studio knows them.
    [void](Set-OldPlayer)
    $stray = { Start-WithoutAdmin "`"$player`" run-video `"$video`" --no-tray --monitor \\.\DISPLAY1" }
    $one = & $stray
    Check 'a player that was left runs' (Wait-For 30 { Get-WallpaperWindow $one }) "process $one"
    $lines = @(Read-Log 'install.log').Count
    [void](Update-ToNew)
    $said = @(Read-Log 'install.log' | Select-Object -Skip $lines)
    Check 'after the update: it is gone' (-not (Get-Process -Id $one -ErrorAction SilentlyContinue)) "process $one"
    Check 'install.log: tells that it was closed' ($said -match 'closed a wallpaper player that was left') ($said -match 'player|frame-tools' -join ' / ')
    $different = @(Get-Different $ownFolder)
    Check 'after the update: every file is there as it was built' ($different.Count -eq 0) $(if ($different) { $different -join ', ' } else { "$($newFiles.Count) files" })
    $now = Wait-OwnPlayer
    Check 'after the update: the wallpaper plays again' (@($now).Count -eq 1) "process $($now.Id)"
    $one = & $stray
    Check 'one that was left runs again' (Wait-For 30 { Get-WallpaperWindow $one }) "process $one"
    Test-Uninstall $ownFolder
    Check 'uninstall: no player of RGB Studio is left' (-not (Get-Player | Where-Object { $_.Path -eq $player })) ((Get-Player | ForEach-Object Path) -join ', ')
    Check 'uninstall: its folder is gone' (-not (Test-Path $ownFolder)) $ownFolder
    Check 'uninstall: the other program goes on' (Get-Process -Id $other.Id -ErrorAction SilentlyContinue) "process $($other.Id)"
    Check 'uninstall: what the wallpapers have stored stays' (Test-Path (Join-Path $stored 'EBWebView\Local State')) $stored

    [void](Update-ToNew)
    Check 'installed again: the wallpaper plays' (Wait-OwnPlayer)
    # As with the checkmark at "Delete the application data".
    [void](Invoke-Setup (Join-Path $ownFolder 'uninstall.exe') '/S /DELETEAPPDATA')
    Check 'uninstall with the app''s data: that is gone' (Wait-For 60 { -not (Test-Path (Split-Path -Parent $stored)) }) (Split-Path -Parent $stored)
    Check 'uninstall with the app''s data: the settings stay' (Test-Path (Join-Path $data 'settings.json')) ((Get-ChildItem $data -Name) -join ', ')
    Stop-Process -Id $other.Id -Force
  }
  # The last version before the filters, the edit panel and the helper for Steam.
  'from-v1.4.1' = {
    $code = Invoke-Setup $Last '/S'
    $exe = Join-Path $ownFolder 'RGB Studio.exe'
    $has = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
    Check 'v1.4.1 is installed, which has no helper for Steam' ($code -eq 0 -and $has -eq '1.4.1' -and -not (Test-Path (Join-Path $ownFolder $helperFile))) "exit code $code, $has, $setupSeconds s"
    Write-UserData $true
    $video = Join-Path $env:PUBLIC 'Videos\wallpaper.avi'
    New-Video $video ([Drawing.Color]::FromArgb(20, 170, 90))
    # Each other than at first, as v1.4.1 saves it.
    $settings = Read-Json 'settings.json'
    $settings | Add-Member wallpapers @{ own = @($video); monitors = @{ [Desktop]::MonitorId() = $video }; fps = 60; volume = 35; muted = $false; pause = $false; atStartup = $true }
    $settings | Add-Member workshopAdult $true
    Write-Text (Join-Path $data 'settings.json') ($settings | ConvertTo-Json -Depth 6)
    Stop-Desktop
    [void](Start-Desktop)
    [void](Start-App $exe)
    $how = { (Get-CimInstance Win32_Process -Filter "Name = 'frame-tools.exe'").CommandLine }
    $right = { param($line) $line -match ' --volume 35 ' -and $line -match ' --unmute' -and $line -match ' --no-pause' }
    $first = Wait-OwnPlayer
    $line = & $how
    Check 'v1.4.1 plays the wallpaper, as was chosen' ($first -and @($first).Count -eq 1 -and (& $right $line)) $line

    # The app and its player go on meanwhile: the installer has to close them.
    $before = Update-ToNew
    Check 'after the update: the player of before is gone' (-not (Get-Process -Id $first.Id -ErrorAction SilentlyContinue)) "process $($first.Id)"
    $second = Wait-OwnPlayer
    $line = & $how
    Check 'after the update: the wallpaper plays again, as was chosen' ($second -and @($second).Count -eq 1 -and (& $right $line)) $line
    Test-New $ownFolder 'HKCU' $true $before -more 'wallpaper player started on \S+: Video$|log of the wallpaper player on \S+: wallpaper-[0-9a-f]{16}$'
    $settings = Read-Json 'settings.json'
    $now = $settings.wallpapers
    Check 'after the update: every choice is still in the settings' `
      (($now.own -join '|') -eq $video -and $now.monitors.([Desktop]::MonitorId()) -eq $video -and $now.fps -eq 60 -and $now.volume -eq 35 -and $now.muted -eq $false -and $now.pause -eq $false -and $now.atStartup -eq $true -and $settings.workshopAdult -eq $true) `
      "$($now | ConvertTo-Json -Compress -Depth 5), workshopAdult $($settings.workshopAdult)"
    Test-Uninstall $ownFolder
    Check 'uninstall: the helper for Steam is gone' (-not (Test-Path (Join-Path $ownFolder $helperFile))) $helperFile
  }
  # Last, as it changes the machine for all others.
  'webview2-missing' = {
    $client = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    $before = (Get-ItemProperty $client -ErrorAction SilentlyContinue).pv
    $setup = Get-Item "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application\*\Installer\setup.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($setup) {
      $code = Invoke-Setup $setup.FullName '--uninstall --msedgewebview --system-level --force-uninstall'
      Note "tried to remove WebView2 $before with $($setup.FullName): exit code $code"
    }
    if ((Get-ItemProperty $client -ErrorAction SilentlyContinue).pv -match '[1-9]') { Check 'WebView2 is gone, so that the installer has to get it' $false "$((Get-ItemProperty $client).pv) is still there"; return }
    Write-UserData $true
    $before = Update-ToNew
    Check 'Microsoft''s setup has installed WebView2 for all users' ((Get-ItemProperty $client -ErrorAction SilentlyContinue).pv -match '[1-9]' -and (Read-Log 'install.log') -match 'WebView2 [\d.]+ is there now \(0\)') ((Read-Log 'install.log') -match 'WebView2')
    Test-New $ownFolder 'HKCU' $true $before
    Test-Uninstall $ownFolder
  }
}

Note "$((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version), PowerShell $($PSVersionTable.PSVersion), session $((Get-Process -Id $PID).SessionId), admin $([Native]::IsElevated($PID)), screen $([Windows.Forms.SystemInformation]::VirtualScreen.Size)"
foreach ($name in $cases.Keys) {
  if ($Only -and $Only -notcontains $name) { continue }
  Start-Case $name
  try { Reset-Machine; & $cases[$name] }
  catch { Check 'went through to the end' $false "$_ $($_.ScriptStackTrace)" }
  try { Save-Screenshot (Join-Path $Out "$name-end.png"); Complete-Case }
  catch { Note "couldn't keep the logs: $_" }
}
Stop-Everything
Complete-Tests $Out
