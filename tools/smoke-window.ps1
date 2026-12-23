# Looks into the running app on a real Windows: the page in its WebView2 window,
# the window itself, and an update that the app does by itself. For a throwaway
# machine with admin rights only: it refuses to run unless CI is "true".
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-window.ps1 `
#     -New <new setup> -Smoke <rgb-studio.exe made with --features smoke-test> -Out <folder for pictures and logs>
#
# The first part uses the app as people get it. For the rest its exe is replaced
# by the one of the test build (app\src\smoke.rs), which has a debugging port and
# unloads the page after 20 seconds instead of 10 minutes.
param(
  [Parameter(Mandatory)][string]$New,
  [Parameter(Mandatory)][string]$Smoke,
  [Parameter(Mandatory)][string]$Out
)
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }
. (Join-Path $PSScriptRoot 'smoke-common.ps1')

$New = (Resolve-Path $New).Path
$Smoke = (Resolve-Path $Smoke).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$address = 'http*://tauri.localhost/*'
$global:page = $null

function Open-App {
  $watch = [Diagnostics.Stopwatch]::StartNew()
  [void](Start-App $exe)
  $app = Wait-For 30 { Get-MainApp $exe }
  $window = Wait-For 60 { Get-VisibleWindow $app.ProcessId }
  Check 'the window opens' $window "$([math]::Round($watch.Elapsed.TotalSeconds, 1)) s after the start"
  $app
}
# The window can be shown before its page is there.
function Read-Page($script, $wanted = '.', [int]$seconds = 30) {
  $answer = Wait-For $seconds { $got = Invoke-Page $page $script; if ($got -match $wanted) { $got } }
  if ($answer) { $answer } else { Invoke-Page $page $script }
}
function Get-BadMessages { @($page.Messages | Where-Object { $_ -match '^(error|warning|exception|console\.(error|warning|assert))' }) }
function Test-Messages($when) {
  $bad = @(Get-BadMessages)
  Check "no error in the page's console, no CSP message: $when" ($bad.Count -eq 0) $(if ($bad) { $bad -join ' / ' } else { "$($page.Messages.Count) messages" })
}

# ---- As people get it ----
function Test-Shipped {
  Check 'the shipped exe has no debugging port' (-not (Select-String -LiteralPath $exe -Pattern 'remote-debugging-port' -SimpleMatch -Quiet)) 'searched the exe'
  Check 'the test build has one (so the search works)' (Select-String -LiteralPath $Smoke -Pattern 'remote-debugging-port' -SimpleMatch -Quiet)

  # What a program of the user could set to get into the app.
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9444'
  $app = Open-App
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $null
  $window = Get-Window $app.ProcessId
  [void](Wait-For 30 { @(Get-WebViews $app.ProcessId).Count -ge 4 })
  Start-Sleep 5
  $listening = Get-NetTCPConnection -State Listen -LocalPort 9222, 9444 -ErrorAction SilentlyContinue
  Check 'nobody can open a debugging port with a variable' (-not $listening) $(if ($listening) { "port $($listening.LocalPort)" } else { 'ports 9222 and 9444 are closed' })
  Save-Screenshot (Join-Path $Out 'shipped-window.png')
  Test-Colors 'shipped' $window
  $texts = Wait-For 40 { $all = Get-Texts $window; if ($all -match '^Connected') { $all } }
  $missing = @('Devices', 'Effects', 'Profiles', 'Peripherals', 'Settings', 'Minimize', 'Maximize', 'Close' | Where-Object { $texts -notcontains $_ })
  Check 'shipped: the page has its texts and says it is connected' ($texts -and $missing.Count -eq 0) $(if ($texts) { $texts -join ' | ' } else { "only: $((Get-Texts $window) -join ' | ')" })
  Show-Memory 'shipped, window open' $app.ProcessId

  # With the real mouse. These clicks go through the page and its commands.
  $before = [Native]::RectOf($window)
  Push-TitleButton $window 'maximize'
  Check 'maximize button: fills the screen' (Wait-For 10 { [Native]::IsZoomed($window) }) ([Native]::RectOf($window))
  Start-Sleep 1
  Save-Screenshot (Join-Path $Out 'shipped-maximized.png')
  Push-TitleButton $window 'maximize'
  [void](Wait-For 10 { -not [Native]::IsZoomed($window) })
  Start-Sleep 1
  Check 'once more: as it was' (-not [Native]::IsZoomed($window) -and "$([Native]::RectOf($window))" -eq "$before") "$before, now $([Native]::RectOf($window))"

  [void][Native]::MoveWindow($window, 20, 20, 900, 640, $true)
  Start-Sleep 1
  $before = [Native]::RectOf($window)
  [Native]::Drag($before.Left + 420, $before.Top + 18, $before.Left + 480, $before.Top + 58)
  Start-Sleep 1
  $after = [Native]::RectOf($window)
  Check 'dragging the title bar moves the window' ($after.Left -eq $before.Left + 60 -and $after.Top -eq $before.Top + 40) "$before, then $after"

  foreach ($button in 'minimize', 'close') {
    Push-TitleButton $window $button
    Check "$button button: hides the window, the app goes on" ((Wait-For 10 { -not [Native]::IsWindowVisible($window) }) -and (Get-MainApp $exe)) "visible: $([Native]::IsWindowVisible($window))"
    $second = Start-App $exe
    Check 'started again: shows the window it has' (Wait-For 20 { [Native]::IsWindowVisible($window) }) "visible: $([Native]::IsWindowVisible($window))"
    Check 'the second copy has ended' ($second.WaitForExit(10000) -and @(Get-App).Count -eq 1) "$(@(Get-App).Count) process(es)"
  }
}

# ---- Started by the scheduled task, at logon or for a program without admin rights ----
function Test-HandOver {
  Stop-Everything
  $before = @(Read-Log 'app.log').Count
  Start-ScheduledTask -TaskName 'RGB Studio'
  $app = Wait-For 20 { Get-MainApp $exe }
  Check 'the scheduled task starts the app, as admin' ($app -and $app.CommandLine -like '*--minimized*' -and [Native]::IsElevated($app.ProcessId)) $app.CommandLine
  [void](Wait-For 60 { @(Read-Log 'app.log' | Select-Object -Skip $before) -match ' connected:' })
  Start-Sleep 2
  Check 'in the tray: no window and no page are made' (-not (Get-Window $app.ProcessId) -and -not (Get-WebViews $app.ProcessId)) "$(@(Get-WebViews $app.ProcessId).Count) WebView2 processes"
  Show-Memory 'started in the tray' $app.ProcessId

  $told = Join-Path $env:PUBLIC 'task.txt'
  $id = Start-WithoutAdmin "powershell.exe -NoProfile -Command `"Start-Sleep 3; (Get-ScheduledTask 'RGB Studio').Actions[0].Execute *>&1 | Out-File '$told'; reg.exe add HKCU\Software\SmokeTest; reg.exe add HKCU\Software\Policies\SmokeTest`""
  Check 'a program can be started without admin rights here' (-not [Native]::IsElevated($id)) "process $id"
  [void](Wait-For 30 { -not (Get-Process -Id $id -ErrorAction SilentlyContinue) })
  $answer = if (Test-Path $told) { (Get-Content $told -Raw).Trim() }
  Check 'it can read the scheduled task' ($answer -eq $exe) $answer
  # A policy there could name another program as WebView2, which we would load.
  Check 'it can write to the user''s registry, but not to its policies' ((Test-Path 'HKCU:\Software\SmokeTest') -and -not (Test-Path 'HKCU:\Software\Policies\SmokeTest'))

  foreach ($state in 'while it is in the tray', 'while it is not running') {
    if ($state -eq 'while it is not running') { Stop-Everything }
    $id = Start-WithoutAdmin "`"$exe`""
    $app = Wait-For 45 { Get-MainApp $exe | Where-Object { $_.ProcessId -ne $id -and (Get-VisibleWindow $_.ProcessId) } }
    Check "opened without admin rights $state`: the window opens, as admin" ($app -and [Native]::IsElevated($app.ProcessId)) $app.CommandLine
    Check "$state`: through the task, which needs no prompt" ($app.CommandLine -like '*--minimized*') $app.CommandLine
    Check "$state`: only that one is left" (Wait-For 10 { @(Get-App).Count -eq 1 }) "$(@(Get-App).Count) process(es)"
    if (-not $app) {
      Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'RGB Studio|consent|powershell|schtasks' } |
        ForEach-Object { Note "$($_.Name) $($_.ProcessId), started by $($_.ParentProcessId): $($_.CommandLine)" }
    }
  }
}

# ---- The page ----
function Test-Page($app) {
  $global:page = Open-Page 9222 $address
  Check 'the page is loaded' $page $page.Url
  if (-not $page) { throw 'no page' }
  Check 'it has the state of the app' ((Read-Page "document.querySelector('#appVersion').textContent" '\d') -eq "`"v$version`"") (Read-Page "document.querySelector('#appVersion').textContent")
  $label = Read-Page "document.querySelector('#connLabel').textContent" 'Connected|Failed' 90
  Check 'it says that OpenRGB is connected' ($label -match 'Connected') $label
  Check 'it shows the effects' ((Read-Page "document.querySelectorAll('#effectTiles > *').length" '[1-9]') -match '^[1-9]') (Read-Page "document.querySelectorAll('#effectTiles > *').length")

  # Commands of every kind, with what they have to answer on a PC without devices.
  $calls = @(
    , @('attach', 'rgb.attach()', '(?=.*"connected":true)(?=.*"devices":\[\])(?=.*"theme":"kara")')
    , @('connect', 'rgb.connect()', '"ok":true')
    , @('refresh', 'rgb.refresh()', '"ok":true')
    , @('listEffects', 'rgb.listEffects()', '"rainbowWave"')
    , @('sensors', 'rgb.sensors()', '"cpu":.*"gpu":')
    , @('hw', 'rgb.hw()', '"kraken":false.*"monsgeek":false')
    , @('appInfo', 'rgb.appInfo()', '"version":"1\.')
    , @('getSettings', 'rgb.getSettings()', '"smokeTest"')
    , @('setSettings', 'rgb.setSettings({ smokeTest: "changed" })', '"ok":true')
    , @('getSettings again', 'rgb.getSettings()', '"smokeTest":"changed"')
    , @('saveProfile', 'rgb.saveProfile("Smoke")', '"ok":true.*"Smoke"')
    , @('loadProfiles', 'rgb.loadProfiles()', '"Night".*"Smoke"')
    , @('applyProfile', 'rgb.applyProfile("Smoke")', '"ok":true')
    , @('applyAll', 'rgb.applyAll({ effectId: "static" })', '"ok":true')
    , @('autoSetZones', 'rgb.autoSetZones("max")', '"ok":true')
    , @('setTitleBar', 'rgb.setTitleBar("#0c0911")', '^null$')
    , @('periph.integrations', 'rgb.periph.integrations()', '^\{')
    , @('periph.scan', 'rgb.periph.scan()', '"ok":')
    , @('periph.kbScan', 'rgb.periph.kbScan()', '"ok":false')
    , @('periph.runAction', 'rgb.periph.runAction({ id: "nobody" })', '"ok":false')
    , @('lcd.status', 'rgb.lcd.status()', '"ok":')
    , @('lcd.overlayGet', 'rgb.lcd.overlayGet()', 'No NZXT Kraken detected')
    , @('lcd.overlaySet', 'rgb.lcd.overlaySet({ intervalMs: 5000 })', 'No NZXT Kraken detected')
    , @('giphyDownload elsewhere', 'rgb.giphyDownload("https://example.com/a.gif", "a")', 'Only giphy\.com')
    , @('update.check', 'rgb.update.check()', '"state":"available".*"version":"1\.')
  )
  foreach ($call in $calls) {
    $answer = Invoke-Page $page $call[1]
    Check "command: $($call[0])" ($answer -match $call[2]) $answer
  }
  $answer = Invoke-Page $page "__TAURI__.core.invoke('plugin:window|destroy')"
  Check 'a command the page has no right to is refused' ($answer -match 'threw: .*not allowed') $answer

  $picture = "new Promise((done) => { const i = new Image(); i.onload = () => done(i.naturalWidth); i.onerror = () => done('refused'); i.src = rgb.fileUrl('{0}'); })"
  $answer = Invoke-Page $page $picture.Replace('{0}', $media.Replace('\', '\\'))
  Check 'the remembered LCD picture is shown' ($answer -eq '64') "width $answer"
  Test-Messages 'after all commands'

  # These are refused, and the browser says so in the console. If that didn't
  # arrive here, the checks for a page without messages would mean nothing.
  $answer = Invoke-Page $page $picture.Replace('{0}', (Join-Path $env:SystemRoot 'Web\Wallpaper\Windows\img0.jpg').Replace('\', '\\'))
  Check 'another picture on the disk is refused' ($answer -eq '"refused"') $answer
  $answer = Invoke-Page $page $picture.Replace("rgb.fileUrl('{0}')", "'https://example.com/a.png'")
  Check 'a picture from elsewhere is refused' ($answer -eq '"refused"') $answer
  $said = Wait-For 10 { [void](Invoke-Page $page '1'); $bad = @(Get-BadMessages); if ($bad -match 'img0' -and $bad -match 'Content Security Policy') { $bad } }
  Check 'both are errors in the console, so those would be seen' $said $(if ($said) { $said -join ' / ' } else { "only: $($page.Messages -join ' / ')" })
  $answer = Invoke-Page $page "(location.href = 'https://example.com/', new Promise((done) => setTimeout(() => done(location.href), 2000)))"
  Check 'the page can''t go elsewhere' ($answer -match 'tauri\.localhost') $answer
  $page.Messages.Clear()

  foreach ($name in 'effects', 'profiles', 'periph', 'settings', 'devices') {
    Push-InPage $page "nav button[data-page=$name]"
    Start-Sleep 1
    Check "page: $name" ((Invoke-Page $page "document.querySelector('.page.visible').id") -eq "`"page-$name`"")
    Save-Screenshot (Join-Path $Out "page-$name.png")
    Test-Colors "page $name" (Get-Window $app.ProcessId)
  }
  Test-Messages 'after opening every page'
}

# ---- The page goes while the window is hidden ----
function Test-Unload($app, [bool]$maximized) {
  $state = if ($maximized) { 'maximized' } else { 'ordinary' }
  $window = Get-Window $app.ProcessId
  $rect = [Native]::RectOf($window)
  if ($maximized) {
    Push-InPage $page '#winMax'
    [void](Wait-For 10 { [Native]::IsZoomed($window) })
  } else {
    [void][Native]::MoveWindow($window, 37, 23, 911, 653, $true)
    Start-Sleep 1
    $rect = [Native]::RectOf($window)
  }
  Show-Memory "$state window open" $app.ProcessId
  Push-InPage $page '#winClose'
  Check "$state window: hidden" (Wait-For 10 { -not [Native]::IsWindowVisible($window) })
  Close-Page $page
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $gone = Wait-For 60 { -not (Get-WebViews $app.ProcessId) -and -not (Get-Window $app.ProcessId) }
  Check "$state window: the page and its WebView2 are gone" $gone "$([math]::Round($watch.Elapsed.TotalSeconds)) s later, $(@(Get-WebViews $app.ProcessId).Count) WebView2 processes"
  Start-Sleep 3
  Show-Memory "$state window unloaded" $app.ProcessId

  [void](Start-App $exe)
  $window = Wait-For 60 { Get-VisibleWindow $app.ProcessId }
  Check "$state window: comes back when the app is started again" ($window -and (Get-MainApp $exe).ProcessId -eq $app.ProcessId)
  Start-Sleep 1
  if ($maximized) {
    Check 'maximized window: is maximized again' ([Native]::IsZoomed($window)) ([Native]::RectOf($window))
  } else {
    Check 'ordinary window: in its place with its size' ("$([Native]::RectOf($window))" -eq "$rect") "$rect, now $([Native]::RectOf($window))"
  }
  $global:page = Open-Page 9222 $address
  Check "$state window: the page is back" ((Read-Page "document.querySelector('#connLabel').textContent" 'Connected') -match 'Connected') (Read-Page "document.querySelector('#connLabel').textContent")
  if ($maximized) {
    [void](Read-Page "document.querySelector('#winMax').getAttribute('aria-label')" 'Restore')
    Push-InPage $page '#winMax'
    [void](Wait-For 10 { -not [Native]::IsZoomed($window) })
    Start-Sleep 1
    Check 'maximized window: the button brings the old size back' (-not [Native]::IsZoomed($window) -and "$([Native]::RectOf($window))" -eq "$rect") "$rect, now $([Native]::RectOf($window))"
  }
  Test-Messages "$state window, after it came back"
}

# Changes that aren't saved are only in the page, so it says that it has to stay.
function Test-Unsaved($app) {
  $window = Get-Window $app.ProcessId
  [void](Invoke-Page $page 'rgb.win.keepPage(true)')
  Push-InPage $page '#winClose'
  Check 'the window is hidden' (Wait-For 10 { -not [Native]::IsWindowVisible($window) })
  Start-Sleep 30
  Check '30 s later the page is still there' ((Invoke-Page $page 'document.title') -eq '"RGB Studio"') "$(@(Get-WebViews $app.ProcessId).Count) WebView2 processes"
  [void](Invoke-Page $page 'rgb.win.keepPage(false)')
  [void](Start-App $exe)
  Check 'the window is back' (Wait-For 20 { [Native]::IsWindowVisible($window) })
}

# ---- An update from start to end, started in the page ----
function Test-Update($app) {
  Check 'the page offers the update' ((Read-Page "[document.querySelector('#updBanner').hidden, document.querySelector('#updTitle').textContent].join()" '^"false') -match '^"false.*1\.') (Read-Page "document.querySelector('#updTitle').textContent")
  Save-Screenshot (Join-Path $Out 'page-update.png')
  $process = Get-Process -Id $app.ProcessId
  $family = Get-Family $app.ProcessId
  $watch = [Diagnostics.Stopwatch]::StartNew()
  Push-InPage $page '#updInstall'
  Close-Page $page
  # It downloads and checks the latest release first, with 130 MB.
  $setup = Wait-For 300 { Get-Process | Where-Object { $_.Path -eq $New } }
  Check 'the app has downloaded a release, checked it, and started the installer' $setup "$([math]::Round($watch.Elapsed.TotalSeconds, 1)) s after the click"
  if (-not $setup) { return }
  Check 'the installer has admin rights' ([Native]::IsElevated($setup.Id))
  $watch.Restart()
  Check 'the app ends by itself' ($process.WaitForExit(20000)) "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s"
  Check 'the installer ended' ($setup.WaitForExit(120000)) "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s"
  $log = @(Read-Log 'install.log')
  Check 'the installer did not have to close the app' (-not ($log -match 'closing RGB Studio')) ($log -match 'RGB Studio' | Select-Object -Last 4)
  $left = @($family | Where-Object { $_.Name -ne 'conhost.exe' } | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } | Where-Object { $_ -and -not $_.HasExited })
  Check 'no helper of the old one is left' ($left.Count -eq 0) $(if ($left) { $left.Name -join ', ' } else { "$(@($family).Count) processes ended" })
  Check 'the exe is the shipped one now' ((Get-FileHash $exe).Hash -eq $shippedHash) (Get-Item $exe).VersionInfo.ProductVersion
  $next = Wait-For 30 { Get-MainApp $exe }
  Check 'and was started' ($next -and [Native]::IsElevated($next.ProcessId) -and (Wait-For 60 { Get-VisibleWindow $next.ProcessId })) "process $($next.ProcessId), with its window"
  Check 'what the page had saved is there' ((Read-Json 'settings.json').smokeTest -eq 'changed') (Read-Json 'settings.json').smokeTest
}

# ---- All of it ----
$media = Join-Path $env:PUBLIC 'Pictures\demo picture.png'
$drawing = New-Object Drawing.Bitmap 64, 64
[Drawing.Graphics]::FromImage($drawing).Clear([Drawing.Color]::RoyalBlue)
$drawing.Save($media)
$drawing.Dispose()

$app = $null
$parts = [ordered]@{
  'install' = {
    Write-Text (Join-Path $data 'settings.json') ('{"theme":"kara","smokeTest":"first","lcdMedia":' + (@{ type = 'image'; path = $media } | ConvertTo-Json -Compress) + '}')
    Write-Text (Join-Path $data 'profiles.json') '{"Night":{}}'
    $code = Invoke-Setup $New '/S'
    Check 'installed, not started' ($code -eq 0 -and (Test-Path $exe) -and -not (Get-App)) "exit code $code, $setupSeconds s"
    $script:shippedHash = (Get-FileHash $exe).Hash
  }
  'the app as people get it' = { Test-Shipped }
  'the page' = {
    Stop-Everything
    Copy-Item $Smoke $exe -Force
    $env:RGB_STUDIO_VERSION = '1.0.0'
    $env:RGB_STUDIO_SETUP = $New
    $env:RGB_STUDIO_SETUP_SHA256 = (Get-FileHash $New).Hash.ToLower()
    $script:app = Open-App
    Test-Page $app
  }
  'unloading the page' = { Test-Unload $app $false }
  'unloading the page of a maximized window' = { Test-Unload $app $true }
  'a page with unsaved changes' = { Test-Unsaved $app }
  'an update' = { Test-Update $app }
  'the logs' = {
    # The app that the update has started is still finding its devices.
    [void](Wait-For 60 { ((Read-Log 'app.log') -join "`n") -match '(?s) installing update .* connected:' })
    Test-AppLog 0 'installing update 1\.\d+\.\d+$'
    Test-Task $exe $true
  }
  'started by the scheduled task' = { Test-HandOver }
  'uninstall' = { Test-Uninstall $ownFolder }
}
foreach ($name in $parts.Keys) {
  Start-Case $name
  try { & $parts[$name] }
  catch {
    Check 'went through to the end' $false "$_ $($_.ScriptStackTrace)"
    try { Save-Screenshot (Join-Path $Out "failed-$($name -replace ' ', '-').png") } catch { }
  }
}
Write-Host '  install.log:'
Show-Log 'install.log'
Write-Host '  app.log:'
Show-Log 'app.log'
Copy-Item (Join-Path $data '*.log') $Out
Stop-Everything
Complete-Tests $Out
