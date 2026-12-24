# Plays wallpapers on a real Windows, as a user would: picks them in the page and
# looks whether the bundled player shows them behind the icons, without admin
# rights. For a throwaway machine with admin rights only: it refuses to run unless
# CI is "true".
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-wallpaper.ps1 `
#     -New <new setup> -Smoke <rgb-studio.exe made with --features smoke-test> `
#     -SteamDll <the made-up steam_api64.dll of crates\steam-helper\tests> -Out <folder for pictures and logs>
#
# The app's exe is replaced by the one of the test build (app\src\smoke.rs), which
# has a debugging port, unloads the page after 20 seconds instead of 10 minutes,
# and can have a second monitor on a machine with one.
#
# Steam and all wallpapers are made up here, but for the list in Browse Workshop,
# which is Steam's own. The scene is one plain layer, which needs nothing of
# Wallpaper Engine; real scenes can't be tried here. Nor can a real subscription: the
# made-up library only says what Steam would say.
param(
  [Parameter(Mandatory)][string]$New,
  [Parameter(Mandatory)][string]$Smoke,
  [Parameter(Mandatory)][string]$SteamDll,
  [Parameter(Mandatory)][string]$Out
)
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }
. (Join-Path $PSScriptRoot 'smoke-common.ps1')
. (Join-Path $PSScriptRoot 'smoke-desktop.ps1')

$New = (Resolve-Path $New).Path
$Smoke = (Resolve-Path $Smoke).Path
$SteamDll = (Resolve-Path $SteamDll).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$browsers = Join-Path $env:LOCALAPPDATA 'rgb-studio'
$secondMonitor = Join-Path $env:PUBLIC 'second monitor'
$global:page = $null
$script:app = $null
$script:list = $null # Steam's answer, if it gives this machine one

# ---- What there is to play ----
# Steam's own folder, and a library elsewhere with a space and letters beyond
# ASCII in its name. (This file is read as ANSI.)
$steam = Join-Path $env:PUBLIC 'Steam'
$drive = if (Test-Path 'D:\') { 'D:' } else { 'C:' }
$library = "$drive\Spiele & Gr$([char]0xF6)$([char]0xDF)e\Steam Library"
$workshop = 'steamapps\workshop\content\431960'
$engine = Join-Path $steam 'steamapps\common\wallpaper_engine'
$pictureFile = Join-Path $env:PUBLIC "Pictures\my w$([char]0xE4)llpaper.png"
$gifFile = Join-Path $env:PUBLIC 'Pictures\one that moves.gif'
$brokenFile = Join-Path $env:PUBLIC 'Videos\broken video.mp4'

$colors = @{
  picture = [Drawing.Color]::FromArgb(230, 20, 120)
  gif     = [Drawing.Color]::FromArgb(0, 204, 204) # one that Windows has in every GIF
  video   = [Drawing.Color]::FromArgb(20, 170, 90)
  web     = [Drawing.Color]::FromArgb(30, 90, 220)
  preset  = [Drawing.Color]::FromArgb(240, 140, 20)
  scene   = [Drawing.Color]::FromArgb(130, 60, 200)
  steam   = [Drawing.Color]::FromArgb(200, 40, 40)
}
# A page with one setting, for its color.
$shadePage = @'
<!doctype html><meta charset="utf-8"><title>Smoke</title><body style="margin:0;background:#fff"><script>
window.wallpaperPropertyListener = { applyUserProperties(changed) {
  if (!changed.shade) return;
  const parts = changed.shade.value.split(' ').map((part) => Math.round(part * 255));
  document.body.style.background = `rgb(${parts})`;
} };
</script>
'@
# As Wallpaper Engine has a color in its files.
function Get-Parts($color) { ($color.R, $color.G, $color.B | ForEach-Object { ($_ / 255).ToString('0.####', [Globalization.CultureInfo]::InvariantCulture) }) -join ' ' }

function New-WorkshopItem($where, $id, $project) {
  $folder = Join-Path $where "$workshop\$id"
  Write-Text (Join-Path $folder 'project.json') ($project | ConvertTo-Json -Depth 6)
  $folder
}
function New-Library {
  $listed = '"libraryfolders"{"0"{"path" "' + $steam.Replace('\', '\\') + '"}"1"{"path" "' + $library.Replace('\', '\\') + '" "label" ""}}'
  Write-Text (Join-Path $steam 'steamapps\libraryfolders.vdf') $listed
  # As Steam writes it.
  New-Item -Force 'HKCU:\Software\Valve\Steam' | Out-Null
  Set-ItemProperty 'HKCU:\Software\Valve\Steam' SteamPath $steam.Replace('\', '/').ToLower()

  $folder = New-WorkshopItem $steam '1001' @{ title = 'Smoke Video'; type = 'video'; file = 'clip one.avi'; preview = 'preview.jpg' }
  New-Video (Join-Path $folder 'clip one.avi') $colors.video
  New-Picture (Join-Path $folder 'preview.jpg') $colors.video 96 64

  $folder = New-WorkshopItem $library '1002' @{ title = 'Smoke Page'; type = 'web'; file = 'index.html'; preview = 'preview.png'
    general = @{ properties = @{ shade = @{ type = 'color'; text = 'Shade'; order = 1; value = (Get-Parts $colors.web) } } } }
  New-Picture (Join-Path $folder 'preview.png') $colors.web 96 64
  Write-Text (Join-Path $folder 'index.html') $shadePage
  # In another library than what it is based on.
  [void](New-WorkshopItem $steam '1003' @{ title = 'Smoke Preset'; dependency = '1002'; preset = @{ shade = (Get-Parts $colors.preset) } })

  # Its color is a setting as well.
  $folder = New-WorkshopItem $library '1004' @{ title = 'Smoke Scene'; type = 'scene'; file = 'scene.json'
    general = @{ properties = @{ tint = @{ type = 'color'; text = 'Tint'; order = 1; value = (Get-Parts $colors.scene) } } } }
  Write-Text (Join-Path $folder 'scene.json') (@{
    general = @{ orthogonalprojection = @{ width = 640; height = 480 }; clearcolor = '0 0 0' }
    objects = @(@{ id = 1; name = 'All of it'; image = 'models/plain.json'; origin = '320 240 0'; size = '640 480'; color = @{ user = 'tint'; value = (Get-Parts $colors.scene) } })
  } | ConvertTo-Json -Depth 6)
  Write-Text (Join-Path $folder 'models\plain.json') '{"material":"materials/plain.json"}'
  Write-Text (Join-Path $folder 'materials\plain.json') '{"passes":[{"shader":"genericimage2","textures":[]}]}'

  $folder = New-WorkshopItem $library '1005' @{ title = 'Smoke Program'; type = 'application'; file = 'run.exe' }
  Copy-Item "$env:SystemRoot\System32\whoami.exe" (Join-Path $folder 'run.exe')
  [void](New-WorkshopItem $library '1006' @{ title = 'Smoke Half'; type = 'video'; file = 'clip.mp4' })
  foreach ($one in @('1007', 'Smoke Goes'), @('1008', 'Smoke Vanishes')) {
    $folder = New-WorkshopItem $library $one[0] @{ title = $one[1]; type = 'video'; file = 'clip.avi' }
    New-Video (Join-Path $folder 'clip.avi') $colors.video
  }
  $folder = New-WorkshopItem $library '1009' @{ title = 'Smoke Torn'; type = 'web'; file = 'index.html' }
  $noise = New-Object byte[] 20000
  (New-Object Random 7).NextBytes($noise)
  [IO.File]::WriteAllBytes((Join-Path $folder 'index.html'), $noise)

  $folder = New-WorkshopItem $library '1010' @{ title = 'Smoke Wrong'; type = 'scene'; file = 'scene.json' }
  Write-Text (Join-Path $folder 'scene.json') '{"objects": 5'

  New-Picture $pictureFile $colors.picture
  New-Picture $gifFile $colors.gif
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $brokenFile) | Out-Null
  [IO.File]::WriteAllBytes($brokenFile, $noise)
}

# ---- The page ----
function Open-App {
  [void](Start-App $exe)
  $script:app = Wait-For 30 { Get-MainApp $exe }
  if (-not (Wait-For 60 { Get-VisibleWindow $app.ProcessId })) { throw 'no window' }
  Open-Tab
}
function Open-Tab {
  Close-Page $page
  $global:page = Open-Page 9222 'http*://tauri.localhost/*'
  if (-not $page) { throw 'no page' }
  [void](Wait-For 30 { (Invoke-Page $page "document.querySelector('#appVersion').textContent") -match '\d' })
  Push-InPage $page 'nav button[data-page="wallpapers"]'
  if (-not (Wait-For 60 { (Invoke-Page $page "document.querySelector('#wpNow').hidden") -eq 'false' })) { throw "the tab has no answer: $(Invoke-Page $page 'rgb.wallpapers.get()')" }
}
# What the tab says.
function Read-Tab {
  Invoke-Page $page @'
(() => { const text = (e, s) => { const x = e.querySelector(s); return x && !x.hidden ? x.textContent.trim() : '' };
  return {
    rows: [...document.querySelectorAll('.wp-now-row')].map((r) => ({ title: text(r, 'b'), said: text(r, '.wp-said'), state: r.querySelector('.status-dot').className.replace('status-dot', '').trim(), again: !!r.querySelector('.wp-again') })),
    message: text(document, '#wpMsg'),
    notes: ['wpNoPlayer', 'wpEngineRuns', 'wpNoEngine', 'wbNoEngine', 'wpEmpty'].filter((id) => !document.getElementById(id).hidden).join(' '),
    monitors: [...document.querySelectorAll('#wpMonitors:not([hidden]) button')].map((b) => b.textContent),
  } })()
'@ | ConvertFrom-Json
}
function Read-Rows { @((Read-Tab).rows | ForEach-Object { "$($_.title): $($_.said)" }) -join ' / ' }
function Get-Cards {
  $cards = Invoke-Page $page @'
[...document.querySelectorAll('#wpGrid .wp-card')].map((c) => ({ title: c.querySelector('.wp-title').textContent, kind: c.querySelector('.wp-kind').textContent,
  why: (c.querySelector('.wp-why') || {}).textContent || '', can: c.querySelector('.wp-play').getAttribute('aria-disabled') !== 'true',
  picture: (c.querySelector('img') || {}).naturalWidth || 0 }))
'@ | ConvertFrom-Json
  $cards | ForEach-Object { $_ }
}
function Search-Tab($title) {
  [void](Invoke-Page $page "(() => { const s = document.querySelector('#wpSearch'); s.value = '$title'; s.dispatchEvent(new Event('input', { bubbles: true })); })()")
}
function Push-Tab($selector) {
  [void](Invoke-Page $page "document.querySelector('$selector').scrollIntoView({ block: 'nearest' })")
  Push-InPage $page $selector
}
# Clicks a wallpaper, found by its title.
function Select-Wallpaper($title) {
  Search-Tab $title
  $cards = @(Get-Cards)
  if ($cards.Count -ne 1) { throw "$($cards.Count) wallpapers match $title" }
  # A card that has just come under the pointer takes no click for a moment.
  Start-Sleep 1
  Push-Tab '.wp-card .wp-play'
}
# Waits until the tab says this of the only wallpaper.
function Wait-State($title, $state, [int]$seconds = 40) {
  Wait-For $seconds { $rows = @((Read-Tab).rows); if ($rows.Count -eq 1 -and $rows[0].title -eq $title -and $rows[0].state -eq $state) { $rows[0] } }
}
# Has the page keep what it says of the wallpapers and when, from now on. Asked
# for it from here, it may have said "Starting..." and "Playing" in between.
function Watch-Tab {
  [void](Invoke-Page $page @'
(() => { const box = document.querySelector('#wpNowRows');
  if (window.smokeSaid) { window.smokeSaid.length = 0; return }
  const said = window.smokeSaid = [];
  new MutationObserver(() => box.querySelectorAll('.wp-now-row').forEach((row) => {
    const title = row.querySelector('b').textContent, text = row.querySelector('.wp-said').textContent, last = said[said.length - 1];
    if (!last || last.title !== title || last.text !== text) said.push({ title, text, at: Date.now() });
  })).observe(box, { childList: true, subtree: true });
})()
'@)
}
function Update-Library {
  Push-Tab '#wpRescan'
  [void](Wait-For 20 { (Invoke-Page $page "document.querySelector('#wpRescan').disabled") -eq 'false' })
}

# ---- The panel beside the list, where a wallpaper is changed ----
function Read-Panel {
  Invoke-Page $page @'
(() => ({ open: !document.querySelector('#wpEdit').hidden, title: document.querySelector('#weTitle').textContent, said: document.querySelector('#weSaid').textContent,
  settings: [...document.querySelectorAll('#weParts .we-one')].filter((one) => !one.hidden).map((one) => { const i = one.querySelector('input, select, textarea'); return { id: i.id, name: one.querySelector('label').textContent, value: i.type === 'checkbox' ? String(i.checked) : i.value }; }) }))()
'@ | ConvertFrom-Json
}
function Get-PanelText { $now = Read-Panel; "$($now.title): $(($now.settings | ForEach-Object { "$($_.name) $($_.value)" }) -join ', '); it says: $($now.said)" }
function Get-InPanel($name) { @((Read-Panel).settings | Where-Object { $_.name -eq $name })[0].value }
# With the button beside what plays.
function Open-Panel($title) {
  Push-Tab '.wp-now-row .we-open'
  if (-not (Wait-For 10 { $now = Read-Panel; $now.open -and $now.title -eq $title -and @($now.settings).Count })) { throw "the panel doesn't show ${title}: $(Get-PanelText)" }
}
# What the player finds where it looks for its own settings: the app writes them anew
# before each start. Of two players' it is the newest.
function Get-PlayerSettings {
  $file = Get-ChildItem "$browsers\wallpaper-*\player*\frame-rust\settings.json" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
  if ($file) { [IO.File]::ReadAllText($file.FullName) }
}
# Does something in the page that starts the one player anew, and waits for the next.
function Test-Anew($what, $title, [scriptblock]$change) {
  $before = @(Get-Player | ForEach-Object { $_.Id })
  & $change
  $now = Wait-For 40 { Get-Player | Where-Object { $_.Id -notin $before -and (Get-WallpaperWindow $_.Id) } }
  $on = Wait-State $title 'on'
  Check "${what}: it is started anew" ($on -and $now -and @($now).Count -eq 1) "process $before, then $($now.Id), $(Read-Rows)"
}
# As the user's hand does it: the page hears of each step, and then that the hand is off.
function Set-InPanel($what, $title, $name, $value) {
  $id = @((Read-Panel).settings | Where-Object { $_.name -eq $name })[0].id
  if (-not $id) { throw "the panel has no setting $name. $(Get-PanelText)" }
  Test-Anew $what $title { [void](Invoke-Page $page "(() => { const i = document.querySelector('#$id'); i.value = '$value'; for (const what of ['input', 'change']) i.dispatchEvent(new Event(what, { bubbles: true })); })()") }
  Check "${what}: the panel has it, and says that it plays" (Wait-For 10 { (Get-InPanel $name) -eq $value -and (Read-Panel).said -eq 'Playing' }) (Get-PanelText)
}
# `part` is "own" or "picture".
function Reset-InPanel($what, $title, $part) { Test-Anew $what $title { Push-Tab ".we-reset[data-part=`"$part`"]" } }
function Close-Panel {
  Push-Tab '#weClose'
  if (-not (Wait-For 5 { -not (Read-Panel).open })) { throw 'the panel stays open' }
}
# Ends the app the hard way and starts it anew.
function Restart-App {
  Close-Page $page
  $global:page = $null
  Stop-Process -Id $app.ProcessId -Force
  [void](Wait-For 20 { -not (Get-Player) -and -not (Get-App) })
  Open-App
}

# For a part that begins with an app of its own: one that didn't go through to the end
# leaves its app open.
function Stop-App {
  Close-Page $page
  $global:page = $null
  Get-App | Stop-Process -Force -ErrorAction SilentlyContinue
  [void](Wait-For 20 { -not (Get-App) -and -not (Get-Player) -and -not (Get-Helper) })
}

# ---- Browse Workshop ----
# Its list is Steam's own. There is no Steam here to open an item in, though: this
# makes one that only writes down how it was started.
$steamExe = Join-Path $steam 'steam.exe'
$steamStarts = Join-Path $steam 'starts.txt'
function New-Steam {
  Add-Type -OutputAssembly $steamExe -OutputType WindowsApplication -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Security.Principal;
using System.Text.RegularExpressions;

public static class MadeUpSteam {
  public static void Main(string[] args) {
    var start = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "whoami.exe"), "/groups");
    start.UseShellExecute = false; start.RedirectStandardOutput = true; start.CreateNoWindow = true;
    string groups;
    using (var whoami = Process.Start(start)) groups = whoami.StandardOutput.ReadToEnd();
    bool admin = new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator);
    string level = Regex.Match(groups, @"S-1-16-(\d+)").Groups[1].Value;
    File.AppendAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "starts.txt"),
      string.Join(" ", args) + ", integrity level " + level + ", admin " + admin + "\r\n");
  }
}
'@
}
function Get-SteamStarts { @(if (Test-Path $steamStarts) { Get-Content $steamStarts }) }
# What Steam keeps about these items: `installed` are finished, the others only
# subscribed to.
function Write-SteamItems($ids, [switch]$Installed) {
  $each = { param($more) ($ids | ForEach-Object { "`t`t`"$_`"`r`n`t`t{`r`n`t`t`t`"manifest`"`t`t`"1`"$more`r`n`t`t}`r`n" }) -join '' }
  $lines = "`"AppWorkshop`"`r`n{`r`n`t`"appid`"`t`t`"431960`"`r`n`t`"WorkshopItemsInstalled`"`r`n`t{`r`n$(if ($Installed) { & $each "`r`n`t`t`t`"size`"`t`t`"500`"" })`t}`r`n" +
    "`t`"WorkshopItemDetails`"`r`n`t{`r`n$(& $each '')`t}`r`n}`r`n"
  Write-Text (Join-Path $steam 'steamapps\workshop\appworkshop_431960.acf') $lines
}

function Show-View($view) { Push-Tab "#wpView button[data-v=$view]" }
# Has the page keep what the app answers, from now on.
function Watch-Answers {
  [void](Invoke-Page $page @'
(() => { const all = rgb.wallpapers, browse = all.browse;
  window.smokeAnswers = [];
  window.smokePictures = {};
  all.browse = async (query) => {
    const start = performance.now(), r = await browse(query);
    for (const one of r.items || []) window.smokePictures[one.id] = one.picture;
    window.smokeAnswers.push({ search: query.search, page: query.page, ok: r.ok, error: r.error || '', unreadable: !!r.unreadable, items: (r.items || []).length, pages: r.pages, count: r.count, ms: Math.round(performance.now() - start), asked: JSON.stringify(query) });
    return r;
  };
})()
'@)
}
# What the view shows. A picture counts as drawn once it is loaded and decoded.
# `missing` are the addresses of those in view that aren't, though Steam's list has
# them.
function Read-Browse {
  Invoke-Page $page @'
(() => { const grid = document.querySelector('#wbGrid'), box = grid.getBoundingClientRect(), cards = [...grid.querySelectorAll('.wp-card')];
  const drawn = (c) => { const i = c.querySelector('img'); return !!i && i.complete && i.naturalWidth > 0; };
  const inView = cards.filter((c) => { const r = c.getBoundingClientRect(); return r.bottom > box.top && r.top < box.bottom; });
  const listed = window.smokePictures || {}, has = inView.filter((c) => listed[c.dataset.id]);
  return { hidden: document.hidden, focus: document.hasFocus(), ids: cards.map((c) => c.dataset.id), inView: inView.length, drawn: inView.filter(drawn).length,
    have: has.length, missing: has.filter((c) => !drawn(c)).map((c) => listed[c.dataset.id]),
    loading: inView.filter((c) => { const i = c.querySelector('img'); return i && !i.complete; }).length,
    pictures: grid.querySelectorAll('img').length, last: cards.indexOf(inView[inView.length - 1]) + 1,
    foot: document.querySelector('#wbFoot').textContent, error: !!document.querySelector('#wbFoot .err'),
    buttons: [...document.querySelectorAll('#wbFoot button')].map((b) => b.textContent), answers: window.smokeAnswers };
})()
'@ | ConvertFrom-Json
}
# Waits for the answer to what was asked for after so many others. If Steam doesn't
# answer, it is asked once more, with the page's own button. That Steam refuses or is
# slow here says nothing about the app: then this only warns, and gives nothing. An
# answer that can't be read is a failure. Whoever came from a preset gets a way back too.
function Wait-Answer($what, [int]$after) {
  foreach ($try in 1, 2) {
    $answer = Wait-For 90 { $all = @((Read-Browse).answers); if ($all.Count -gt $after) { $all[-1] } }
    if (-not $answer -or $answer.ok -or $answer.unreadable) { break }
    Note "${what}: no list after $($answer.ms) ms: $($answer.error)"
    $now = Read-Browse
    Check "${what}: the page says why there is none, with two ways on" ($now.error -and $now.foot.StartsWith($answer.error) -and ($now.buttons -join ', ') -match '^Try again, Open the Workshop in Steam(, Go back)?$') $now.foot
    if ($try -eq 1) {
      Start-Sleep 30
      $after = @((Read-Browse).answers).Count
      Push-Tab '#wbFoot button'
    }
  }
  if ($answer -and -not $answer.ok -and -not $answer.unreadable) {
    Write-Host "::warning title=Steam::Steam gave this machine no list, so a part of Browse Workshop wasn't tried ($what): $($answer.error)"
    return
  }
  Check "${what}: Steam's answer can be read" ($answer.ok -and $answer.items -gt 0) "$($answer.items) items, page $($answer.page) of $($answer.pages), $($answer.count) in all, after $($answer.ms) ms $($answer.error)"
  if ($answer.ok) { $answer }
}
# In place of Steam's list, so that the rest can be tried without it. The items have
# three numbers from `first` on, and can be found by them.
function Use-MadeUpList([int]$first = 1) {
  [void](Invoke-Page $page (@'
(() => { const items = [1, 2, 3].map((n) => ({ id: String(3000000000 + n), title: 'Made up ' + n, picture: null, kind: 'web', subscribers: n, size: 1048576, path: null }));
  rgb.wallpapers.browse = async ({ search }) => {
    const found = items.filter((one) => !/^\d+$/.test(search) || one.id === search), answer = { ok: true, page: 1, pages: 1, count: found.length };
    window.smokeAnswers.push({ ...answer, search, items: found.length, ms: 0 });
    return { ...answer, items: found };
  };
})()
'@).Replace('[1, 2, 3]', "[$($first..($first + 2) -join ', ')]"))
  Push-Tab '#wbFoot button'
  Check 'a made-up list is shown in its place' (Wait-For 10 { @((Read-Browse).ids).Count -eq 3 }) (Read-Browse).foot
}
# The pictures in view that are drawn, on the screen: how many of them have more
# colors than an empty place, which is almost of one color.
function Measure-Pictures {
  $rect = [Native]::RectOf((Get-Window $app.ProcessId))
  $places = Invoke-Page $page @'
(() => { const box = document.querySelector('#wbGrid').getBoundingClientRect(), d = devicePixelRatio;
  return [...document.querySelectorAll('#wbGrid .wp-pic')].filter((p) => { const i = p.querySelector('img'); return i && i.complete && i.naturalWidth > 0; }).map((p) => p.getBoundingClientRect()).filter((r) => r.top >= box.top && r.bottom <= box.bottom)
    .map((r) => [r.left * d + 4, r.top * d + 4, r.width * d - 8, r.height * d - 8].map(Math.round));
})()
'@ | ConvertFrom-Json
  $counts = @($places | ForEach-Object { (Get-AreaColors ($rect.Left + $_[0]) ($rect.Top + $_[1]) $_[2] $_[3]).Count })
  [pscustomobject]@{ Full = @($counts | Where-Object { $_ -gt 100 }).Count; All = $counts.Count; Text = "colors of each: $($counts -join ', ')" }
}
# Waits until the pictures in view are there, or failed. Gives what the view shows.
# If there is none at all, that is so once nothing has changed for two seconds.
function Wait-Pictures([int]$seconds = 60) {
  Start-Sleep -Milliseconds 500
  $none = @{ looks = 0 }
  [void](Wait-For $seconds {
    $now = Read-Browse
    if ($now.loading) { $none.looks = 0 } elseif ($now.pictures) { $true } else { $none.looks++; $none.looks -gt 10 }
  })
  Read-Browse
}
# Asks Steam's picture host from here, as the page's browser would. Gives why there is
# no picture, or nothing if there is one.
$pictureTrouble = @{}
function Get-PictureTrouble($address) {
  if (-not $script:agent) { $script:agent = Invoke-Page $page 'navigator.userAgent' | ConvertFrom-Json }
  if ($pictureTrouble[$address]) { return $pictureTrouble[$address] }
  try {
    $type = "$((Invoke-WebRequest $address -UseBasicParsing -TimeoutSec 10 -UserAgent $agent).Headers['Content-Type'])"
    if ($type -like 'image/*') { return }
    $why = "it is $type"
  } catch { $why = $_.Exception.Message }
  $pictureTrouble[$address] = $why
  $why
}
# How many pictures the page owes in this view: those that Steam's list has, without
# those that the host doesn't give to this machine at all. That says nothing about the
# app, so it only warns. One that the page doesn't show though the host gives it stays
# owed.
function Get-Owed($what, $now) {
  $refused = @($now.missing | ForEach-Object { Get-PictureTrouble $_ })
  if ($refused) { Write-Host "::warning title=Steam::Steam's picture host refused this machine $($refused.Count) of $($now.have) pictures, so those weren't tried ($what): $($refused[0])" }
  $now.have - $refused.Count
}
# Whether the page has pictures, or can't have any.
function Test-HasPictures($what, $now) { $now.pictures -gt 0 -or (Get-Owed $what $now) -eq 0 }
# Some items have no picture, and one or the other may not load.
function Test-Pictures($what) {
  $now = Wait-Pictures
  $owed = Get-Owed $what $now
  if ($now.inView -and $owed -le 0) { Note "${what}: no picture to look at, $($now.have) of $($now.inView) in view have one"; return }
  Check "${what}: the pictures are drawn" ($now.inView -gt 0 -and $now.drawn -ge 0.75 * $owed) "$($now.drawn) of $owed, $($now.inView) wallpapers in view, $($now.have) of them with a picture, $($now.pictures) loaded in all"
  if (-not $now.drawn) { return }
  Start-Sleep 1
  $seen = Measure-Pictures
  Check "${what}: and can be seen on the screen" ($seen.Full -ge 0.75 * $seen.All -and ($seen.All -gt 0 -or $owed -lt $now.inView)) "$($seen.Full) of $($seen.All), $($seen.Text)"
}
# What the page's own WebView2 takes, by what its processes are for.
function Show-Browser($when) {
  $all = @(Get-WebViews $app.ProcessId)
  $kinds = $all | Group-Object { if ($_.CommandLine -match '--type=([\w-]+)') { $Matches[1] } else { 'browser' } } | ForEach-Object { "$($_.Name) $((Get-Memory $_.Group).Private)" }
  $memory = Get-Memory $all
  Write-Host ('  memory: {0}: WebView2 x{1}: {2} MB private ({3}), {4} MB working set' -f $when, $memory.Count, $memory.Private, ($kinds -join ', '), $memory.Working)
}
function Get-Badge($id) {
  Invoke-Page $page "(() => { const text = (s) => (document.querySelector('#wbGrid .wp-card[data-id=`"$id`"] ' + s) || {}).textContent || ''; return { badge: text('.wp-badge'), why: text('.wp-why') } })()" | ConvertFrom-Json
}
function Push-Card($id) {
  $card = "#wbGrid .wp-card[data-id=`"$id`"] .wp-play"
  # It takes no click for a moment after the last one.
  if (-not (Wait-For 10 { (Invoke-Page $page "document.querySelector('$card').getAttribute('aria-disabled')") -eq 'null' })) { throw "the card of $id is off" }
  Push-OnCard $id '.wp-play'
}
# It takes no click either for a moment after the page has made or moved it.
function Push-OnCard($id, $selector) {
  Start-Sleep 1
  Push-Tab "#wbGrid .wp-card[data-id=`"$id`"] $selector"
}
# Has the page keep all that a card says from now on, without what it says already.
# Asked for it from here, some of it would be gone again.
function Watch-Card($id) {
  [void](Invoke-Page $page @"
(() => { const card = document.querySelector('#wbGrid .wp-card[data-id="$id"]'), said = window.smokeCard = [];
  const now = () => (card.querySelector('.wp-badge') || {}).textContent || '';
  let last = now();
  new MutationObserver(() => { if (now() !== last) said.push(last = now()) }).observe(card, { childList: true, subtree: true, characterData: true });
})()
"@)
}
function Get-CardSaid { @(Invoke-Page $page 'window.smokeCard' | ConvertFrom-Json | ForEach-Object { $_ }) }
# Opens the list, Steam's or in its place a made-up one, and gives the first items in it
# that nobody has subscribed to.
function Open-Browse($what, [int]$count) {
  Watch-Answers
  Show-View 'browse'
  if (-not (Wait-Answer $what 0)) { Use-MadeUpList 4 }
  $ids = @(Wait-For 10 { $free = @((Read-Browse).ids | Where-Object { (Get-Badge $_).badge -eq 'Subscribe' } | Select-Object -First $count); if ($free.Count -eq $count) { $free } } | Where-Object { $_ })
  if ($ids.Count -ne $count) { throw "there aren't $count wallpapers to try" }
  $ids
}
# The errors in the page's console. A picture that Steam doesn't have any more is none
# of ours.
function Test-Console {
  $bad = @($page.Messages | Where-Object { $_ -match '^(error|warning|exception|console\.(error|warning|assert))' -and $_ -notmatch '^error: Failed to load resource: .* https://(images\.steamusercontent\.com|steamuserimages-a\.akamaihd\.net)/' })
  Check 'no error in the page''s console' ($bad.Count -eq 0) ($bad -join ' / ')
}
# Clicks the desktop beside the window with the real mouse, and then its title bar.
# Gives what the page has heard of that.
function Switch-Away {
  [void](Invoke-Page $page "(() => { const heard = window.smokeFocus; if (heard) { heard.length = 0; return } window.smokeFocus = []; for (const what of ['blur', 'focus']) window.addEventListener(what, () => window.smokeFocus.push(what)) })()")
  $heard = { (Invoke-Page $page 'window.smokeFocus' | ConvertFrom-Json | ForEach-Object { $_ }) -join ', ' }
  $rect = [Native]::RectOf((Get-Window $app.ProcessId))
  [Native]::Click($rect.Left - 60, $rect.Top + 400)
  [void](Wait-For 5 { (& $heard) -match 'blur' })
  [Native]::Click($rect.Left + 420, $rect.Top + 18)
  [void](Wait-For 5 { (& $heard) -match 'focus' })
  Start-Sleep 1
  & $heard
}
# One that was opened in Steam from here, and one that was subscribed to in Steam
# itself, are not finished: whatever the user does, neither says "Play".
function Test-NotYet($what, $opened, $other) {
  $right = { (Get-Badge $opened).badge -eq 'Waiting for Steam' -and (Get-Badge $other).badge -eq 'Subscribe' }
  $say = { "'$((Get-Badge $opened).badge)' and '$((Get-Badge $other).badge)'" }
  # The app looks every three seconds.
  Start-Sleep 8
  Check "${what}: neither says Play" (& $right) (& $say)
  $heard = Switch-Away
  Check "${what}: nor after the user was away" ($heard -match '^blur.*focus$' -and (& $right)) "$(& $say), the page heard: $heard"
  Show-View 'mine'
  Update-Library
  $mine = @(Get-Cards | Where-Object { $_.title -like 'From Steam *' -and $_.can })
  Show-View 'browse'
  Start-Sleep 1
  Check "${what}: nor after a new look, which finds both" ($mine.Count -eq 2 -and (& $right)) "$(& $say), in My wallpapers: $($mine.title -join ', ')"
}

# ---- The icon in the tray ----
# Its menu's window, if that is open.
function Get-IconMenu { Get-WindowsOfClass $app.ProcessId '#32768' | Where-Object { [Native]::IsWindowVisible($_) } | Select-Object -First 1 }
# What is in it: as Windows has it, or else as a screen reader gets it.
function Get-MenuTexts($menu) {
  $texts = @([Desktop]::MenuTexts($menu))
  if ($texts -contains 'Quit RGB Studio') { return $texts }
  $texts + @(try { Get-Texts $menu } catch { "$_" })
}
# Clicks the icon, and gives the menu once its items can be read. The app itself
# asks the taskbar for the icon's place first, and opens none if it has none. It
# isn't clicked again while a menu is open.
function Open-IconMenu {
  $icon = [Desktop]::TrayWindow($app.ProcessId)
  $ready = { $open = Get-IconMenu; if ($open -and (Get-MenuTexts $open) -contains 'Quit RGB Studio') { $open } }
  $click = { if (-not (Get-IconMenu)) { [void][Desktop]::OpenTrayMenu($icon) }; Wait-For 1 $ready }
  $menu = Wait-For 4 $click
  if (-not $menu) {
    Show-Icon $icon
    $menu = Wait-For 10 $click
  }
  $menu
}
# Gives whether it is closed, and stays so: a click that came late opens another.
function Close-IconMenu {
  $icon = [Desktop]::TrayWindow($app.ProcessId)
  [bool](Wait-For 8 { if (Get-IconMenu) { [Desktop]::CloseTrayMenu($icon); $false } else { Start-Sleep 1; -not (Get-IconMenu) } })
}
# What there is of the icon and its menu.
function Get-MenuState {
  $open = Get-IconMenu
  $items = if ($open) { (Get-MenuTexts $open) -join ' | ' } else { 'none' }
  "menu: $items; $(Get-IconState ([Desktop]::TrayWindow($app.ProcessId))); $([Desktop]::TrayWindows() -join ' | ')"
}
function Test-Icon($what) {
  $menu = Open-IconMenu
  $state = Get-MenuState
  if (-not $menu) { Save-Screenshot (Join-Path $Out 'failed-tray.png') }
  $closed = Close-IconMenu
  Check $what ($menu -and $closed) "closed again: $closed; $state"
}

# Clicks "Quit RGB Studio" in it. Gives when, or nothing if there was none to click.
function Push-Quit {
  $menu = Open-IconMenu
  Check 'the icon''s menu is open' $menu (Get-MenuState)
  if (-not $menu) {
    Save-Screenshot (Join-Path $Out 'failed-tray.png')
    [void](Close-IconMenu)
    return
  }
  $at = [Desktop]::MenuPlace($menu, 'Quit RGB Studio')
  if (-not $at) {
    $named = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), 'Quit RGB Studio'
    $box = [Windows.Automation.AutomationElement]::FromHandle($menu).FindFirst('Descendants', $named).Current.BoundingRectangle
    $at = [int]($box.X + $box.Width / 2), [int]($box.Y + $box.Height / 2)
  }
  Get-Date
  [Native]::Click($at[0], $at[1])
}

# ---- The helper that talks to Steam ----
$helperFile = Join-Path $ownFolder 'resources\bin\rgb-steam.exe'
$steamCalls = Join-Path $engine 'calls.txt'
$steamDoes = Join-Path $engine 'does.txt'
function Get-Helper { @(Get-CimInstance Win32_Process -Filter "Name = 'rgb-steam.exe'") }
# What the made-up library was asked for.
function Get-SteamCalls { @(if (Test-Path $steamCalls) { Get-Content $steamCalls }) }
# As Steam does it at the end of a download: the files are there, and it says so.
function Complete-Item($id, $project, $html) {
  $folder = New-WorkshopItem $steam $id $project
  if ($html) { Write-Text (Join-Path $folder 'index.html') $html }
  Write-SteamItems (Get-ChildItem (Join-Path $steam $workshop) -Name) -Installed
}
# The one helper that is at work now, and what rights it has.
function Test-Helper($what) {
  $found = @(Wait-For 20 { Get-Helper })
  $one = $found[0]
  Check "${what}: one helper is at work, the bundled one" ($found.Count -eq 1 -and $one.ExecutablePath -eq $helperFile) (($found | ForEach-Object { "$($_.ProcessId) $($_.CommandLine)" }) -join ' / ')
  if (-not $one) { return }
  # It may end while it is looked at.
  $level, $admin = try { [Desktop]::Integrity($one.ProcessId); [Native]::IsElevated($one.ProcessId) } catch { "unknown: $_", $true }
  Check "${what}: it isn't admin, and the app has started it" ($level -eq 8192 -and -not $admin -and $one.ParentProcessId -eq $app.ProcessId) `
    "integrity level $level, admin $admin, started by process $($one.ParentProcessId), the app is $($app.ProcessId)"
  $one
}
function Test-NoHelper($what, [int]$seconds) {
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $gone = Wait-For $seconds { -not (Get-Helper) }
  Check "${what}: the helper is gone" $gone "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s$(if (-not $gone) { ', still there: ' + (Get-Helper).ProcessId })"
}

# ---- What is on the screen ----
# Hides what is in front of the desktop, the app too, looks for the color, and
# brings the app back.
function Test-Seen($what, $color, [int]$off = 12) {
  $window = if ($app) { Get-VisibleWindow $app.ProcessId }
  [void][Desktop]::Clear()
  $seen = Wait-For 40 { $part = Get-Share $color $off; if ($part -gt 60) { $part } }
  if (-not $seen) { $seen = Get-Share $color $off }
  $script:lastSeen = $seen
  Copy-Item (Join-Path $Out 'wallpaper.png') (Join-Path $Out "$($what -replace '\W+', '-').png") -Force
  if ($window) {
    [Desktop]::Unhide($window)
    Start-Sleep 1
  }
  Check "${what}: can be seen" ($seen -gt 60) "$seen% of the screen in its color, the middle is $middle"
}
# After Test-Seen and the end of the player: whether the desktop is itself again.
# The player only has it drawn anew when it ends by itself, which it never does
# here, so its last picture could stay.
function Test-NotSeen($what, $color, [int]$off = 12) {
  $window = Get-VisibleWindow $app.ProcessId
  [void][Desktop]::Clear()
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $gone = Wait-For 5 { (Get-Share $color $off) -lt 5 }
  $seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
  $now = Get-Share $color $off
  Copy-Item (Join-Path $Out 'wallpaper.png') (Join-Path $Out "$($what -replace '\W+', '-').png") -Force
  if ($window) {
    [Desktop]::Unhide($window)
    Start-Sleep 1
  }
  Check "${what}: its picture is gone from the desktop" $gone "$lastSeen% of the screen in its color before, $now% after $seconds s, the middle is $middle"
}
# Waits until the wallpaper is on the desktop and in sight. The tab says "Playing"
# as soon as there is a process, and what a case then does to it would come too
# early. Gives the player.
function Wait-Shown($what, $title, $color, [int]$off = 12) {
  $row = Wait-State $title 'on'
  $now = Wait-For 30 { Get-Player | Where-Object { Get-WallpaperWindow $_.Id } }
  Check "${what}: $title is on the desktop" ($row -and $now -and @($now).Count -eq 1) "process $($now.Id), $(Read-Rows)"
  Test-Seen $what $color $off
  $now
}
# The one player that runs now, with all that can be said about it.
function Test-Player($what, [switch]$Again) {
  $found = @(Get-Player)
  Check "${what}: one player, the bundled one" ($found.Count -eq 1 -and $found[0].Path -eq $player) "$($found.Id) $($found.Path)"
  if (-not $found) { return }
  $id = $found[0].Id
  $window = Wait-For 30 { Get-WallpaperWindow $id }
  Check "${what}: its window is behind the icons" $window $(if ($window) { [Desktop]::Path($window) -join ' < ' } else { ([Desktop]::WindowsOf($id) | ForEach-Object { [Desktop]::Path($_) -join ' < ' }) -join '; ' })
  if ($window) { Check "${what}: it fills the screen" ("$([Native]::RectOf($window))" -eq "0,0 $([Desktop]::Screen())") "$([Native]::RectOf($window)), the screen has $([Desktop]::Screen())" }
  if ($Again) { return $found[0] }
  $family = @(Get-Family $id)
  $high = @($family | Where-Object { [Desktop]::Integrity($_.ProcessId) -ne 8192 -and $_.Name -ne 'msedgewebview2.exe' -or [Desktop]::Integrity($_.ProcessId) -gt 8192 })
  Check "${what}: nothing of it is admin" ([Desktop]::Integrity($id) -eq 8192 -and -not [Native]::IsElevated($id) -and $high.Count -eq 0) `
    "integrity level $([Desktop]::Integrity($id)), $($family.Count) processes: $(($family.Name | Sort-Object -Unique) -join ', ')"
  $found[0]
}
# Memory, and how much of one processor core is used, over ten seconds.
function Show-Load($what, [int]$id) {
  Show-Memory $what $id
  $used = { (Get-Family $id | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum }
  $before = & $used
  $watch = [Diagnostics.Stopwatch]::StartNew()
  Start-Sleep 10
  Write-Host ('  processor: {0}: {1:N1}% of one core (of {2})' -f $what, (100 * ((& $used) - $before) / $watch.Elapsed.TotalMilliseconds), $env:NUMBER_OF_PROCESSORS)
}
function Show-PlayerLogs {
  foreach ($log in Get-ChildItem $data -Filter 'wallpaper-*.log') { Write-Host "  $($log.Name):"; Show-Log $log.Name }
}
# What the player that was started last has said. The one before it has a log too.
function Read-PlayerLog {
  $log = @((Read-Log 'app.log') -match ' log of the wallpaper player on ')[-1] -replace '^.*: ', ''
  Read-Log "$log.log"
}
# Waits for the window of the next player, a scene's, to become visible, and looks
# at once whether the scene was loaded by then, by what the player says before it
# draws. On a slow machine that look may come late and miss a window that was
# visible too early, but it never blames one that wasn't. `how` tells how often
# the window was seen while it was hidden, and `hidden` when that was last.
function Wait-FirstPicture($before) {
  $hidden = 0; $at = 0
  $end = (Get-Date).AddSeconds(40)
  while ((Get-Date) -lt $end) {
    foreach ($id in @(Get-Player | Where-Object { $_.Id -ne $before } | ForEach-Object { $_.Id })) {
      $window = [Desktop]::WindowsOf($id) | Where-Object { [Desktop]::Path($_)[0] -like 'FrameRustWallpaperWindow_*' } | Select-Object -First 1
      if (-not $window) { continue }
      $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
      if (-not [Native]::IsWindowVisible($window)) { $hidden++; $at = $now; continue }
      $said = @(Read-PlayerLog)
      return @{ visible = $true; hidden = $at; loaded = [bool]($said -match '^Target FPS '); how = "seen $hidden times while it was hidden, then visible; the log had $($said.Count) lines" }
    }
    Start-Sleep -Milliseconds 5
  }
  @{ visible = $false; hidden = $at; loaded = $false; how = "never visible, seen $hidden times while it was hidden" }
}
# Watches a player that is replaced until the next one's window is visible. The old
# one's is looked at first: if neither was visible, there was nothing on the desktop.
function Watch-Replaced([int]$before) {
  $old = Get-WallpaperWindow $before
  if (-not $old) { $old = [IntPtr]::Zero } # it has ended already
  $both = 0; $neither = 0; $most = 1; $shown = $false
  $end = (Get-Date).AddSeconds(40)
  while (-not $shown -and (Get-Date) -lt $end) {
    $there = [Native]::IsWindowVisible($old)
    $players = @(Get-Player)
    $most = [math]::Max($most, $players.Count)
    $next = $players | Where-Object { $_.Id -ne $before } | Select-Object -First 1
    $shown = [bool]($next -and (Get-WallpaperWindow $next.Id))
    if (-not $shown -and -not $there) { $neither++ } elseif (-not $shown -and $next) { $both++ }
    Start-Sleep -Milliseconds 5
  }
  @{ shown = $shown; both = $shown -and $both -gt 0 -and $most -le 2; neither = $neither -gt 0; most = $most
    how = "next one shown: $shown; before that the old one was seen $both times beside it, and nothing $neither times; at most $most players" }
}
# Where the WebView2 of a player keeps its files.
function Get-BrowserFolder([int]$id) {
  @(Get-WebViews $id | ForEach-Object { if ($_.CommandLine -match '--user-data-dir="?(.+?\\EBWebView)') { $Matches[1] } } | Sort-Object -Unique) -join ', '
}
# Clicks a wallpaper whose window is hidden until it has its first picture, and
# checks that the tab tells that. Gives what Wait-FirstPicture has seen.
function Test-Begin($search, $title) {
  $before = (Get-Player).Id
  Watch-Tab
  Select-Wallpaper $search
  $first = Wait-FirstPicture $before
  Check 'the tab says that it plays' (Wait-State $title 'on') (Read-Rows)
  $said = @(Invoke-Page $page 'window.smokeSaid' | ConvertFrom-Json | ForEach-Object { $_ } | Where-Object { $_.title -eq $title })
  $how = "$(($said | ForEach-Object { "$($_.text) $($_.at - $said[0].at) ms" }) -join ', '); its window: $($first.how)"
  Check 'after it has said that it starts' ($said.Count -eq 2 -and $said[0].text -match '^Starting' -and $said[1].text -eq 'Playing') $how
  Check 'and not before its window could be seen' ($first.visible -and $said.Count -and $said[-1].at -ge $first.hidden) `
    $(if ($first.hidden) { "$($said[-1].at - $first.hidden) ms after it was last hidden" } else { 'it was never seen hidden' })
  $first
}
function Get-Starts { @((Read-Log 'app.log') -match ' wallpaper player started on ').Count }

$parts = [ordered]@{
  'install' = {
    New-Library
    # The user's own files, as if they had been chosen in the dialog.
    Write-Text (Join-Path $data 'settings.json') (@{ wallpapers = @{ own = @($pictureFile, $gifFile, $brokenFile) } } | ConvertTo-Json -Depth 5)
    $code = Invoke-Setup $New '/S'
    Check 'installed' ($code -eq 0 -and (Test-Path $exe)) "exit code $code, $setupSeconds s"
    $files = @(Get-ChildItem (Split-Path -Parent $player) -Recurse -File)
    Check 'the player is there, with its license and notices' ((($files.Name | Sort-Object) -join ' ') -eq 'frame-tools.exe libmpv-2.dll LICENSE.txt THIRD_PARTY_NOTICES.txt') `
      (($files | ForEach-Object { '{0} {1:N0}' -f $_.Name, $_.Length }) -join ', ')
    Check 'the shipped exe can''t be given a monitor that isn''t there' (-not (Select-String -LiteralPath $exe -Pattern 'RGB_STUDIO_SECOND_MONITOR' -SimpleMatch -Quiet)) 'searched the exe'
    Check 'the test build can (so the search works)' (Select-String -LiteralPath $Smoke -Pattern 'RGB_STUDIO_SECOND_MONITOR' -SimpleMatch -Quiet)
    Check 'the helper for Steam is there, but not what only tests have' ((Test-Path $helperFile) -and -not (Get-ChildItem $ownFolder -Recurse -Filter 'steam_api*')) "$((Get-Item $helperFile -ErrorAction SilentlyContinue).Length) bytes"
    Copy-Item $Smoke $exe -Force
    Check 'no player has ever run here' (-not (Test-Path $browsers) -and -not (Test-Path (Join-Path $env:LOCALAPPDATA 'frame-rust'))) $browsers
    $shell = [Desktop]::Shell()
    Note "Explorer is process $shell, elevated $([Native]::IsElevated($shell)), integrity level $([Desktop]::Integrity($shell))"
    Stop-Desktop
    # Its desktop keeps the size it had when it was started, unlike the first one.
    if ([Desktop]::Screens() -contains '1920x1080') { [void][Desktop]::SetScreen('1920x1080') }
    $shell = Start-Desktop
    Check 'Explorer runs as on an ordinary PC' ([Desktop]::Integrity($shell) -eq 8192 -and -not [Native]::IsElevated($shell)) "integrity level $([Desktop]::Integrity($shell))"
  }
  'the library' = {
    Open-App
    Test-Icon 'its icon in the tray has a menu'
    Check 'the app runs as admin' ([Desktop]::Integrity($app.ProcessId) -eq 12288 -and [Native]::IsElevated($app.ProcessId)) "integrity level $([Desktop]::Integrity($app.ProcessId))"
    $cards = @(Wait-For 20 { $all = @(Get-Cards); if ($all.Count -and -not ($all | Where-Object { $_.title -in 'Smoke Video', 'Smoke Page' -and -not $_.picture })) { $all } })
    Check 'both Steam libraries and the user''s own files are found' ($cards.Count -eq 13) (($cards | ForEach-Object { "$($_.title) ($($_.kind))" }) -join ', ')
    Check 'their pictures are shown' ($cards.Count -and -not ($cards | Where-Object { $_.title -in 'Smoke Video', 'Smoke Page' -and $_.picture -ne 96 })) (($cards | ForEach-Object { "$($_.title) $($_.picture)" }) -join ', ')
    $why = { param($title) ($cards | Where-Object { $_.title -eq $title -and -not $_.can }).why }
    Check 'a program can''t be picked' ((& $why 'Smoke Program') -match 'program') (& $why 'Smoke Program')
    Check 'half of a download can''t' ((& $why 'Smoke Half') -match 'downloading') (& $why 'Smoke Half')
    Check 'a scene needs Wallpaper Engine' ((& $why 'Smoke Scene') -match 'Needs Wallpaper Engine' -and (Read-Tab).notes -eq 'wpNoEngine') "$(& $why 'Smoke Scene'); shown: $((Read-Tab).notes)"
    Search-Tab 'Smoke Program'
    Start-Sleep 1
    Push-Tab '.wp-card .wp-play'
    Start-Sleep 2
    Check 'nothing runs as long as nothing is picked' (-not (Get-Player) -and (Get-Starts) -eq 0 -and @((Read-Tab).rows).Count -eq 0) 'no player'

    New-Item -ItemType Directory -Force -Path "$engine\assets" | Out-Null
    Update-Library
    Search-Tab 'Smoke'
    $cards = @(Get-Cards)
    Check 'with the engine''s folder, scenes and presets of another library can be picked' (@($cards | Where-Object { $_.title -in 'Smoke Scene', 'Smoke Preset' -and $_.can }).Count -eq 2 -and (Read-Tab).notes -eq '') (($cards | Where-Object { -not $_.can } | ForEach-Object { "$($_.title): $($_.why)" }) -join ', ')
    Show-Load 'the app, window open' $app.ProcessId
  }
  # The first WebView2 player here ever: nobody has made its folder.
  'a picture of the user''s own' = {
    [void](Test-Begin 'llpaper' ([IO.Path]::GetFileNameWithoutExtension($pictureFile)))
    $script:last = Test-Player 'picture'
    Test-Seen 'picture' $colors.picture
    $folder = @(Get-ChildItem $browsers -Directory -ErrorAction SilentlyContinue)
    Check 'its browser has a folder of its own' ($folder.Count -eq 1 -and $folder[0].Name -match '^wallpaper-[0-9a-f]{16}$' -and (Test-Path (Join-Path $folder[0].FullName 'EBWebView'))) ($folder.FullName -join ', ')
    Check 'and not the one that all players share' (-not (Test-Path (Join-Path $env:LOCALAPPDATA 'frame-rust\webview-media\EBWebView'))) 'frame-rust\webview-media isn''t used'
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    foreach ($one in @($browsers) + @($folder.FullName)) {
      $id = Start-WithoutAdmin "cmd.exe /d /c echo x > `"$one\smoke.txt`""
      [void](Wait-For 20 { -not (Get-Process -Id $id -ErrorAction SilentlyContinue) })
      $owner = (Get-Acl -LiteralPath $one).Owner
      Check "$(Split-Path -Leaf $one) belongs to the user, who can write to it without admin rights" ($owner -eq $me -and (Test-Path "$one\smoke.txt")) $owner
      Remove-Item "$one\smoke.txt" -ErrorAction SilentlyContinue
    }
    $logs = @(Get-ChildItem $data -Filter 'wallpaper-*.log')
    $owners = @($logs | ForEach-Object { (Get-Acl -LiteralPath $_.FullName).Owner })
    Check 'its log belongs to the user too' ($logs.Count -eq 1 -and $owners[0] -eq $me) "$($logs.Name -join ', '): $($owners -join ', ')"
    Start-Sleep 5
    Show-Load 'the player, with a picture' $last.Id
  }
  'a video' = {
    $before = $last
    Select-Wallpaper 'Smoke Video'
    Check 'the tab says that it plays' (Wait-State 'Smoke Video' 'on') (Read-Rows)
    Check 'the one before it has ended' (-not (Get-Process -Id $before.Id -ErrorAction SilentlyContinue)) "process $($before.Id)"
    $script:last = Test-Player 'video'
    # Without one the app takes the file for no video (has_window in wallpapers.rs).
    $inside = Wait-For 10 { Get-WindowsOfClass $last.Id 'mpv' }
    Check 'video: mpv has its window in the player''s' $inside $(if ($inside) { [Desktop]::Path(@($inside)[0]) -join ' < ' })
    Test-Seen 'video' $colors.video 60
    Show-PlayerLogs
    Show-Load 'the player, with a video' $last.Id
    Show-Load 'the app, window open, with a video' $app.ProcessId
  }
  'a web page' = {
    [void](Test-Begin 'Smoke Page' 'Smoke Page')
    $script:last = Test-Player 'web page'
    Test-Seen 'web page' $colors.web
    Show-PlayerLogs
  }
  # The page that plays gets another color and then its own again. What a page stores
  # must be there after each change, so pages always have the monitor's first folder.
  # Two can't use it at a time, so the old one ends first.
  'a changed page' = {
    $path = "(await rgb.wallpapers.get()).items.find((one) => one.title === 'Smoke Page').path"
    foreach ($one in @('changed', "setLook($path, { own: { shade: '#f08c14' } })", $colors.preset), @('as it was', "resetLook($path, 'own')", $colors.web)) {
      $what, $change, $color = $one
      $before = $last
      $folder = Get-BrowserFolder $before.Id
      $answer = Invoke-Page $page "rgb.wallpapers.$change"
      $seen = Watch-Replaced $before.Id
      Check "${what}: there are never two players" ($seen.shown -and $seen.most -eq 1) "$($seen.how), the app's answer: $("$answer".Substring(0, [math]::Min(80, "$answer".Length)))"
      Check "${what}: the tab says that it plays" (Wait-State 'Smoke Page' 'on') (Read-Rows)
      $script:last = Test-Player "page, $what"
      Check "${what}: the old one has ended" ($last -and $last.Id -ne $before.Id) "process $($before.Id), now $($last.Id)"
      Test-Seen "page, $what" $color
      $now = Get-BrowserFolder $last.Id
      Check "${what}: it stores in the same folder" ($folder -and $now -eq $folder) "$folder, now $now"
    }
    $folders = @(Get-ChildItem $browsers -Directory)
    Check 'and there is no other one' ($folders.Count -eq 1) ($folders.Name -join ', ')
  }
  'a GIF' = {
    $title = [IO.Path]::GetFileNameWithoutExtension($gifFile)
    [void](Test-Begin $title $title)
    $script:last = Test-Player 'GIF'
    Test-Seen 'GIF' $colors.gif
    $folder = Get-BrowserFolder $last.Id
    Check 'after a page its browser has the second folder' ($folder -match '\\wallpaper-[0-9a-f]{16}-2\\EBWebView$') $folder
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $owner = if ($folder) { (Get-Acl -LiteralPath (Split-Path -Parent $folder)).Owner }
    Check 'which belongs to the user' ($owner -eq $me) $owner
  }
  # Both have a browser, each with a folder of its own.
  'a picture after a GIF' = {
    $before = $last
    Select-Wallpaper 'llpaper'
    $seen = Watch-Replaced $before.Id
    Check 'the GIF is seen while the picture loads' ($seen.both -and -not $seen.neither) $seen.how
    Check 'the tab says that it plays' (Wait-State ([IO.Path]::GetFileNameWithoutExtension($pictureFile)) 'on') (Read-Rows)
    $script:last = Test-Player 'picture after a GIF'
    Check 'the GIF has ended' ($last -and $last.Id -ne $before.Id) "process $($before.Id), now $($last.Id)"
    Test-Seen 'picture after a GIF' $colors.picture
    $folder = Get-BrowserFolder $last.Id
    Check 'its browser has the first folder' ($folder -match '\\wallpaper-[0-9a-f]{16}\\EBWebView$') $folder
  }
  'a preset' = {
    Select-Wallpaper 'Smoke Preset'
    Check 'the tab says that it plays' (Wait-State 'Smoke Preset' 'on') (Read-Rows)
    $script:last = Test-Player 'preset'
    Test-Seen 'preset' $colors.preset
  }
  'a scene' = {
    $first = Test-Begin 'Smoke Scene' 'Smoke Scene'
    Check 'its window can''t be seen before it is loaded' $first.loaded $first.how
    Check 'and is behind the icons once the tab says that it plays' (Get-WallpaperWindow (Get-Player).Id)
    $script:last = Test-Player 'scene'
    Test-Seen 'scene' $colors.scene
    Show-PlayerLogs
  }
  # The old one goes on until there is something to see of the next one.
  'a changed scene' = {
    foreach ($fps in 15, 30) {
      $before = $last
      Watch-Tab
      $answer = Invoke-Page $page "rgb.wallpapers.set({ fps: $fps })"
      $seen = Watch-Replaced $before.Id
      Check "${fps} FPS: the old one is seen while the next one loads" ($seen.both -and -not $seen.neither) "$($seen.how), the app's answer: $("$answer".Substring(0, [math]::Min(80, "$answer".Length)))"
      Check "${fps} FPS: the tab says that it plays" (Wait-For 30 { $said = @(Invoke-Page $page 'window.smokeSaid' | ConvertFrom-Json | ForEach-Object { $_.text }); $said.Count -and $said[-1] -eq 'Playing' }) (Read-Rows)
      $script:last = Test-Player "scene with $fps FPS"
      Check "${fps} FPS: the old one has ended" ($last -and $last.Id -ne $before.Id) "process $($before.Id), now $($last.Id)"
      Test-Seen "scene with $fps FPS" $colors.scene
    }
  }
  'settings' = {
    Select-Wallpaper 'Smoke Video'
    $first = Wait-Shown 'before the switch' 'Smoke Video' $colors.video 60
    $line = (Get-CimInstance Win32_Process -Filter "ProcessId = $($first.Id)").CommandLine
    Check 'a video is silent at first' ($line -match 'run-video' -and $line -notmatch '--unmute') $line
    Check 'and stays on the graphics card that Windows has first' ($line -match ' --adapter "" ') $line
    Push-Tab 'label[for=wpMuted]'
    $line = Wait-For 20 { (Get-CimInstance Win32_Process -Filter "Name = 'frame-tools.exe'").CommandLine | Where-Object { $_ -match '--unmute' } }
    Check 'the switch gives it its sound' $line $line
    Push-Tab 'label[for=wpMuted]'
    [void](Wait-For 20 { (Get-CimInstance Win32_Process -Filter "Name = 'frame-tools.exe'").CommandLine | Where-Object { $_ -notmatch '--unmute' } })
    [void](Wait-Shown 'after the switch' 'Smoke Video' $colors.video 60)
  }
  'Collect Diagnostics' = {
    # The player has the title of a web page in its log, of a video it doesn't.
    $pageLog = Join-Path $data 'wallpaper-page.log'
    Write-Text $pageLog 'frame-rust Phase 3 web wallpaper running (1 monitor(s), entry=`index.html`, title="My \"own\" page", mode=x). Press Ctrl-C to stop.'
    $sceneLog = Join-Path $data 'wallpaper-scene.log'
    Write-Text $sceneLog (@("Scene        : $library\$workshop\1004", 'Error: not found: `C:\Users\some one\Videos\My scene.mp4` (os error 2)', 'Error: not found: `\\server1\some one\My scene.mp4` (os error 2)', 'GPU          : Some card (Dx12, present=mailbox, format=Bgra8Unorm, BC=true)',
      'Scene Stats  : ortho=640x480, layers=1 (skipped=2), effects=0 (0 passes)', 'Monitor \\.\DISPLAY1 render warning: too large', 'Monitor \\.\DISPLAY1 render warning: too large') -join "`r`n")
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'diagnose.ps1') | ForEach-Object { Write-Host "    | $_" }
    $lines = @(Get-Content (Join-Path $root 'diagnostics\report.txt'))
    $from = [array]::IndexOf($lines, '==== Wallpapers ====')
    $part = @()
    for ($i = $from + 1; $from -ge 0 -and $i -lt $lines.Count -and $lines[$i] -notmatch '^==== '; $i++) { $part += $lines[$i] }
    $part | ForEach-Object { Write-Host "    | $_" }
    Check 'the report tells of the player and its rights' ($part -match '^running: frame-tools .* without admin rights$' -and $part -match '^player: ') (($part -match 'frame-tools') -join ' / ')
    $players = @($part -match '^player: ')
    Check 'of its version' ($players.Count -ge 1 -and -not ($players -notmatch '  version \d+\.\d+\.\d+$')) ($players -join ' / ')
    Check 'of the graphics card and its driver' ($part -match '^graphics card: \S.*  driver \d[\d.]+ of \d{4}-') (($part -match '^graphics card') -join ' / ')
    Check 'of the card that the monitor hangs on' ($part -match '^monitor \\\\\.\\DISPLAY\d+: \d+x\d+ at \d+ Hz, on \S') (($part -match '^monitor') -join ' / ')
    Check 'of what was started last, by its Workshop number, and of its log' (@($part -match '^last started on \\\\\.\\DISPLAY1: Video, Workshop 1001  at \d{4}-\S+, see wallpaper-[0-9a-f]{16}(-2)?$').Count -eq 1) (($part -match '^last started') -join ' / ')
    Check 'and of how the player draws a scene' ($part -match '^wallpaper-scene: GPU +: Some card' -and $part -match '^wallpaper-scene: Scene Stats ' -and $part -match '^wallpaper-scene: Monitor .* render warning: .*  \(2 times\)$' -and $part -match '^wallpaper-scene: Error: not found: `<file>\.mp4` \(os error 2\)$' -and -not ($part -match '^(wallpaper-|last started).*(Smoke|My scene)')) (($part -match '^wallpaper-') -join ' / ')
    Check 'of both libraries and Wallpaper Engine' (@($part -match '^library: .* there, \d+ wallpapers').Count -eq 2 -and @($part -match 'has Wallpaper Engine$').Count -eq 1) (($part -match '^library') -join ' / ')
    Check 'of Windows'' settings' ($part -match '^User Account Control: on' -and $part -match '^Secondary Logon .*: \w+, start \w+') (($part -match 'Control|Secondary') -join ' / ')
    Check 'and nowhere who uses the PC' (-not ($lines -match '(?i)[\\/]users[\\/]+(?!public|<user>)' -or $lines -match 'some one')) (($lines -match '(?i)[\\/]users[\\/]' | Select-Object -First 3) -join ' / ')
    $kept = [IO.File]::ReadAllText((Join-Path $root 'diagnostics\wallpaper-scene.log.tail.txt'))
    Check 'in the log a path is only a number or a kind of file' ($kept -match '(?m)^Scene +: <Workshop 1004>\s*$' -and $kept -match '`<file>\.mp4`' -and $kept -notmatch '[A-Za-z]:\\|server1|some one') $kept
    # Two of the players', which take turns, and the two from here.
    Check 'and has the end of each player''s log' (@(Get-ChildItem (Join-Path $root 'diagnostics') -Filter 'wallpaper-*.log.tail.txt').Count -eq 4) ((Get-ChildItem (Join-Path $root 'diagnostics') -Name) -join ', ')
    $kept = [IO.File]::ReadAllText((Join-Path $root 'diagnostics\wallpaper-page.log.tail.txt'))
    Check 'without the title of what was played' ($kept.Trim() -eq 'frame-rust Phase 3 web wallpaper running (1 monitor(s), entry=`<file>.html`, mode=x). Press Ctrl-C to stop.') $kept
    $kept = [IO.File]::ReadAllText((Join-Path $root 'diagnostics\settings.json'))
    $had = ($kept | ConvertFrom-Json).wallpapers
    Check 'and the settings are without the user''s own files' (($had.own -join ' ') -eq '<file>.png <file>.gif <file>.mp4' -and @($had.monitors.PSObject.Properties.Value) -contains '<Workshop 1001>' -and $kept -notmatch 'broken video|Pictures') ($had | ConvertTo-Json -Compress)
    $kept = [IO.File]::ReadAllText((Join-Path $root 'diagnostics\app.log'))
    Check 'as the app''s log is' ($kept -match 'wallpaper player started on \\\\\.\\DISPLAY1: Image' -and $kept -notmatch 'broken video|Pictures') "$(($kept -split "`n").Count) lines"
    Remove-Item $pageLog, $sceneLog
  }
  'another resolution' = {
    $was = [Desktop]::Screen()
    # A smaller one, which that desktop has room for.
    $other = '1280x720'
    $before = Get-Player
    $can = $was -eq '1920x1080' -and [Desktop]::Screens() -contains $other
    $code = if ($can) { [Desktop]::SetScreen($other) }
    Check "the screen can be set to $other" ($can -and $code -eq 0) "it is $was, answer '$code', it has $([Desktop]::Screens() -join ', ')"
    if (-not $can -or $code -ne 0) { return }
    foreach ($size in $other, $was) {
      if ($size -eq $was) { [void][Desktop]::SetScreen($was) }
      $right = Wait-For 30 { $window = Get-WallpaperWindow (Get-Player | Select-Object -First 1).Id; if ($window -and "$([Native]::RectOf($window))" -eq "0,0 $size" -and [Desktop]::Screen() -eq $size) { $window } }
      Check "with ${size}: it fills the screen" $right "the screen has $([Desktop]::Screen())"
      Test-Seen "with $size" $colors.video 60
    }
    Check 'it is the same player all the time' ((Get-Player).Id -eq $before.Id) "process $($before.Id), now $((Get-Player).Id)"
  }
  'the page is unloaded' = {
    $before = Wait-Shown 'with the page' 'Smoke Video' $colors.video 60
    $window = Get-Window $app.ProcessId
    Push-InPage $page '#winClose'
    [void](Wait-For 10 { -not [Native]::IsWindowVisible($window) })
    Close-Page $page
    $global:page = $null
    Check 'the page and its WebView2 are gone' (Wait-For 60 { -not (Get-WebViews $app.ProcessId | Where-Object { $_.ParentProcessId -eq $app.ProcessId }) -and -not (Get-Window $app.ProcessId) }) "$(@(Get-WebViews $app.ProcessId).Count) WebView2 processes"
    Start-Sleep 5
    Check 'the same player goes on' ((Get-Player).Id -eq $before.Id) "process $($before.Id), now $((Get-Player).Id)"
    Test-Seen 'without the page' $colors.video 60
    Show-Load 'the app in the tray, with a video' $app.ProcessId
    [void](Start-App $exe)
    [void](Wait-For 60 { Get-VisibleWindow $app.ProcessId })
    Open-Tab
    Check 'the page is back and knows of it' (Wait-State 'Smoke Video' 'on') (Read-Rows)
  }
  # The color that its maker has named, changed in the panel. That of a scene comes from
  # the settings that the app writes for the player: nothing else tells it.
  'a color of its own' = {
    $said = '"0\.94\d* 0\.5[45]\d* 0\.07\d*"'
    foreach ($one in @('Smoke Page', 'Shade', $colors.web), @('Smoke Scene', 'Tint', $colors.scene)) {
      $title, $name, $color = $one
      Select-Wallpaper $title
      [void](Wait-Shown "${title}, as its maker has it" $title $color)
      Open-Panel $title
      $hex = '#{0:x2}{1:x2}{2:x2}' -f $color.R, $color.G, $color.B
      Check "${title}: the panel has its setting, with its maker's color" ((Get-InPanel $name) -eq $hex) (Get-PanelText)
      Set-InPanel "${title}, changed" $title $name '#f08c14'
      Test-Seen "${title}, changed" $colors.preset
      Check "${title}: the color is in the settings that the app gives the player" ((Get-PlayerSettings) -match "`"$name`":$said") (Get-PlayerSettings)
      $line = (Get-CimInstance Win32_Process -Filter "Name = 'frame-tools.exe'").CommandLine
      Check "${title}: and not in its command line" ($line -and $line -notmatch '0\.94') $line
      Close-Panel
    }
    Restart-App
    [void](Wait-Shown 'Smoke Scene, after a new start' 'Smoke Scene' $colors.preset)
    foreach ($one in @('Smoke Scene', 'Tint', $colors.scene), @('Smoke Page', 'Shade', $colors.web)) {
      $title, $name, $color = $one
      if ($title -eq 'Smoke Page') {
        Select-Wallpaper $title
        [void](Wait-Shown "${title}, after a new start" $title $colors.preset)
      }
      Open-Panel $title
      Check "${title}: the panel still has the color" ((Get-InPanel $name) -eq '#f08c14') (Get-PanelText)
      Reset-InPanel "${title}, reset" $title 'own'
      Test-Seen "${title}, reset" $color
      Close-Panel
    }
  }
  # mpv adds to each of a video's colors, and a browser multiplies those of a picture.
  'brightness' = {
    $picture = [IO.Path]::GetFileNameWithoutExtension($pictureFile)
    foreach ($one in @('Smoke Video', 'Smoke Video', $colors.video, '1.2', [Drawing.Color]::FromArgb(71, 221, 141), 60), @('llpaper', $picture, $colors.picture, '0.5', [Drawing.Color]::FromArgb(115, 10, 60), 12)) {
      $search, $title, $color, $value, $then, $off = $one
      Select-Wallpaper $search
      [void](Wait-Shown "$search as it is" $title $color $off)
      Open-Panel $title
      Set-InPanel "$search, brightness $value" $title 'Brightness' $value
      Test-Seen "$search, brightness $value" $then $off
      Note "the player's settings: $(Get-PlayerSettings)"
      Reset-InPanel "$search, reset" $title 'picture'
      Test-Seen "$search, reset" $color $off
      Close-Panel
    }
  }
  'graphics memory' = {
    Select-Wallpaper 'Smoke Scene'
    [void](Wait-Shown 'before the switch' 'Smoke Scene' $colors.scene)
    Test-Anew 'Free graphics memory while paused' 'Smoke Scene' { Push-Tab 'label[for=wpFree]' }
    Check 'the choice is saved, and reaches the player' ((Read-Json 'settings.json').wallpapers.freeMemory -eq $true -and (Get-PlayerSettings) -match '"pause_free_memory":true') (Get-PlayerSettings)
    $scene = (Get-Player).Id
    [void](Wait-For 20 { (Read-PlayerLog) -match '^Target FPS ' })
    Start-Sleep 3
    $before = Get-Memory (Get-Family $scene)
    $window = Get-Window $app.ProcessId
    $watch = [Diagnostics.Stopwatch]::StartNew()
    Push-InPage $page '#winMax'
    $freed = Wait-For 30 { (Read-PlayerLog) -match 'unloading scene GPU resources' }
    Check 'the app''s window covers it: the player frees the memory' ([Native]::IsZoomed($window) -and $freed) "maximized $([Native]::IsZoomed($window)), after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s it says: $freed"
    Start-Sleep 2
    $after = Get-Memory (Get-Family $scene)
    Note "the player's memory: $($before.Private) MB private before, $($after.Private) MB now; in use $($before.Working) MB, then $($after.Working) MB. There is no real graphics card here"
    # What is on the screen could still be the last picture of before.
    try {
      [void][Desktop]::Clear()
      $back = Wait-For 20 { (Read-PlayerLog) -match 'Resuming from free-memory pause' }
      Check 'nothing covers it any more: the same player loads it anew' ($back -and (Get-Player).Id -eq $scene) "process $scene, now $((Get-Player).Id), it says: $back"
      Start-Sleep 1
      Test-Seen 'the scene, once nothing covers it' $colors.scene
    } finally {
      [Desktop]::Unhide($window)
      Start-Sleep 1
      Push-InPage $page '#winMax'
      [void](Wait-For 10 { -not [Native]::IsZoomed($window) })
    }
    Show-PlayerLogs
    Test-Anew 'the switch is off again' 'Smoke Scene' { Push-Tab 'label[for=wpFree]' }
    Check 'and the player hears of that too' ((Get-PlayerSettings) -and (Get-PlayerSettings) -notmatch 'pause_free_memory') (Get-PlayerSettings)
  }
  'the player is killed' = {
    $title = [IO.Path]::GetFileNameWithoutExtension($pictureFile)
    Select-Wallpaper 'llpaper'
    $first = Wait-Shown 'before it is killed' $title $colors.picture
    [void](Wait-For 30 { @(Get-Family $first.Id).Count -ge 6 })
    $family = @(Get-Family $first.Id)
    Stop-Process -Id $first.Id -Force
    Check 'the tab tells that it is being started' (Wait-State $title 'waiting' 5) (Read-Rows)
    $next = Wait-For 30 { Get-Player | Where-Object { $_.Id -ne $first.Id } }
    $left = @(Wait-Gone $family)
    Check 'all that it had started is gone' ($family.Count -gt 1 -and $left.Count -eq 0) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
    Check 'the app has started it again' (@($next).Count -eq 1 -and (Wait-State $title 'on')) "process $($first.Id), then $($next.Id)"
    [void](Test-Player 'killed once')
    Test-Seen 'killed once' $colors.picture

    # Quick ends in a row: two more.
    foreach ($n in 2, 3) {
      $id = Wait-For 30 { (Get-Player).Id }
      Stop-Process -Id $id -Force
      [void](Wait-For 10 { -not (Get-Process -Id $id -ErrorAction SilentlyContinue) })
    }
    $row = Wait-State $title 'failed' 20
    Check 'after three quick ends it has failed, with a reason' ($row -and $row.said -match '^Failed: .+' -and $row.again) (Read-Rows)
    $starts = Get-Starts
    Start-Sleep 15
    Check 'and isn''t started any more' (-not (Get-Player) -and (Get-Starts) -eq $starts) "$starts starts so far"
    Push-Tab '.wp-again'
    Check 'Try again plays it' (Wait-State $title 'on') (Read-Rows)
    [void](Test-Player 'tried again' -Again)
    Test-Seen 'tried again' $colors.picture
  }
  'an item goes' = {
    Select-Wallpaper 'Smoke Goes'
    $before = Wait-Shown 'before it is deleted' 'Smoke Goes' $colors.video 60
    $starts = Get-Starts
    $folder = Join-Path $library "$workshop\1007"
    # As Steam does when the user unsubscribes.
    Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
    Check 'it can be deleted while it plays' (-not (Test-Path -LiteralPath $folder)) $(if (Test-Path -LiteralPath $folder) { 'left are ' + ((Get-ChildItem -LiteralPath $folder -Name) -join ', ') } else { 'nothing is left' })
    # The video begins anew every three seconds, and the app looks after ten
    # whether there is one.
    Start-Sleep 15
    Check 'deleted while it plays: the same player goes on' ((Get-Player).Id -eq $before.Id -and (Get-Starts) -eq $starts -and (Get-WallpaperWindow $before.Id) -and (Wait-State 'Smoke Goes' 'on' 1)) `
      "process $($before.Id), now $((Get-Player).Id), $starts starts, now $(Get-Starts), $(Read-Rows)"
    Test-Seen 'deleted while it plays' $colors.video 60
    Get-Player | Stop-Process -Force
    Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
    $row = Wait-State '1007' 'failed' 30
    if (-not $row) { $row = Wait-State 'Smoke Goes' 'failed' 5 }
    Check 'then the tab says that it is gone' ($row.said -match 'gone|missing') (Read-Rows)
    $starts = Get-Starts
    Start-Sleep 12
    Check 'and nothing is started' (-not (Get-Player) -and (Get-Starts) -eq $starts) "$starts starts so far"

    Remove-Item -LiteralPath (Join-Path $library "$workshop\1008") -Recurse -Force
    Select-Wallpaper 'Smoke Vanishes'
    $said = Wait-For 10 { (Read-Tab).message }
    Check 'one that went before it was picked: the tab says so' ($said -match 'Could not play Smoke Vanishes: .*gone') $said
    Update-Library
    Search-Tab 'Smoke'
    Check 'after a Rescan both are out of the list' (-not (Get-Cards | Where-Object { $_.title -in 'Smoke Goes', 'Smoke Vanishes' })) ((Get-Cards | ForEach-Object title) -join ', ')
  }
  'broken files' = {
    Select-Wallpaper 'broken video'
    $row = Wait-State 'broken video' 'failed' 90
    Show-PlayerLogs
    Check 'a file that is no video: the tab says so' ($row.said -match 'can.t show this video') (Read-Rows)
    Select-Wallpaper 'Smoke Wrong'
    $row = Wait-State 'Smoke Wrong' 'failed' 40
    Show-PlayerLogs
    Check 'a damaged scene: the tab gives the reason' ($row -and $row.said -notmatch 'code') (Read-Rows)
    # A browser shows something for every file.
    Select-Wallpaper 'Smoke Torn'
    [void](Wait-State 'Smoke Torn' 'on')
    Start-Sleep 12
    Check 'a damaged page: its player stays' ((Wait-State 'Smoke Torn' 'on') -and @(Get-Player | Where-Object { Get-WallpaperWindow $_.Id }).Count -eq 1) (Read-Rows)
    Show-PlayerLogs
  }
  'Wallpaper Engine runs' = {
    $stand = Join-Path $engine 'wallpaper64.exe'
    Copy-Item "$env:SystemRoot\System32\PING.EXE" $stand
    $process = Start-Process $stand '-n 600 127.0.0.1' -PassThru -WindowStyle Hidden
    Update-Library
    Check 'the tab says that both would draw on the desktop' (Wait-For 10 { (Read-Tab).notes -match 'wpEngineRuns' }) (Read-Tab).notes
    Stop-Process -Id $process.Id -Force
    [void](Wait-For 10 { -not (Get-Process wallpaper64 -ErrorAction SilentlyContinue) })
    Update-Library
    Check 'and not any more when it has ended' (Wait-For 10 { (Read-Tab).notes -notmatch 'wpEngineRuns' }) "shown: $((Read-Tab).notes)"
  }
  'Stop' = {
    Select-Wallpaper 'Smoke Video'
    [void](Wait-Shown 'a video before Stop' 'Smoke Video' $colors.video 60)
    Push-Tab '#wpStop'
    Check 'the player of a video is gone' (Wait-For 20 { -not (Get-Player) })
    Test-NotSeen 'a video after Stop' $colors.video 60

    Select-Wallpaper 'Smoke Page'
    $last = Wait-Shown 'a page before Stop' 'Smoke Page' $colors.web
    [void](Wait-For 30 { @(Get-Family $last.Id).Count -ge 6 })
    $family = @(Get-Family $last.Id)
    Push-Tab '#wpStop'
    $left = @(Wait-Gone $family)
    Check 'nothing of the player is left' ($family.Count -gt 1 -and $left.Count -eq 0 -and -not (Get-Player)) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
    Check 'the tab says that nothing plays' (@((Read-Tab).rows).Count -eq 0) (Invoke-Page $page "document.querySelector('#wpNowRows').textContent")
    Test-NotSeen 'a page after Stop' $colors.web
    Start-Sleep 5
    Check 'and none comes back' (-not (Get-Player))
  }
  'Explorer starts anew' = {
    foreach ($title in 'Smoke Video', 'Smoke Page') {
      Select-Wallpaper $title
      $before = if ($title -eq 'Smoke Video') { Wait-Shown 'old desktop with a video' $title $colors.video 60 } else { Wait-Shown 'old desktop with a page' $title $colors.web }
      Stop-Desktop
      $shell = Start-Desktop
      Check "${title}: there is a new desktop" ([Desktop]::Integrity($shell) -eq 8192) "process $shell"
      Test-Icon "${title}: the app's icon is in the new tray, with its menu"
      Start-Sleep 5
      $now = Wait-For 90 { $one = Get-Player | Select-Object -First 1; if ($one -and (Get-WallpaperWindow $one.Id)) { $one } }
      Check "${title}: it is on the new desktop" ($now -and $now.Id -ne $before.Id) "process $($before.Id), now $((Get-Player).Id), $(Read-Rows)"
      if ($title -eq 'Smoke Video') { Test-Seen 'new desktop with a video' $colors.video 60 } else { Test-Seen 'new desktop with a page' $colors.web }
    }
  }
  # At logon the app can be faster than Explorer.
  'before there is a desktop' = {
    Close-Page $page
    $global:page = $null
    Stop-Process -Id $app.ProcessId -Force
    Check 'the player ends with the app' (Wait-For 20 { -not (Get-Player) })
    Stop-Desktop
    $starts = Get-Starts
    $lines = @(Read-Log 'app.log').Count
    [void](Start-App $exe '--minimized')
    $script:app = Wait-For 30 { Get-MainApp $exe }
    [void](Wait-For 60 { @(Read-Log 'app.log' | Select-Object -Skip $lines) -match ' connected:' })
    Start-Sleep 5
    Check 'no player is started' (-not (Get-Player) -and (Get-Starts) -eq $starts) "$starts starts so far"
    $icon = [Desktop]::TrayWindow($app.ProcessId)
    $asked = [Desktop]::OpenTrayMenu($icon)
    Check 'without a tray there is no icon, and no menu' ($asked -and -not (Wait-For 3 { Get-IconMenu }) -and -not [Desktop]::HasIcon($icon)) (Get-IconState $icon)
    [void](Start-Desktop)
    Test-Icon 'once there is a tray, the icon is in it, with its menu'
    $now = Wait-For 90 { $one = Get-Player | Select-Object -First 1; if ($one -and (Get-WallpaperWindow $one.Id)) { $one } }
    Check 'once it is there, the wallpaper of the last time is shown again' $now "process $($now.Id)"
    [void](Test-Player 'shown again')
    Test-Seen 'shown again' $colors.web
  }
  'the app is killed' = {
    $last = Get-Player
    [void](Wait-For 30 { @(Get-Family $last.Id).Count -ge 6 })
    $family = @(Get-Family $last.Id)
    Stop-Process -Id $app.ProcessId -Force
    $watch = [Diagnostics.Stopwatch]::StartNew()
    Check 'the player is gone' (Wait-For 20 { -not (Get-Player) }) "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s"
    $left = @(Wait-Gone $family)
    Check 'and so is all that it had started' ($family.Count -gt 1 -and $left.Count -eq 0) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
  }
  # The same end as before an update (studio::quit). A program that is killed
  # can't write to its log that it has ended the player.
  'Quit in the tray' = {
    $begin = @(Read-Log 'app.log').Count
    Open-App
    [void](Wait-Shown 'before Quit' 'Smoke Page' $colors.web)
    # Or it says in its log that it couldn't connect, as it is closing.
    Check 'before Quit: OpenRGB is connected' (Wait-For 60 { @(Read-Log 'app.log' | Select-Object -Skip $begin) -match ' connected: ' })
    Close-Page $page
    $global:page = $null
    $family = @(Get-Family $app.ProcessId)
    $players = @($family | Where-Object { $_.Name -eq 'frame-tools.exe' })
    $process = Get-Process -Id $app.ProcessId
    [void]$process.Handle # or Windows forgets its exit code
    $lines = @(Read-Log 'app.log').Count
    if (-not (Push-Quit)) { return }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $ended = $process.WaitForExit(15000)
    $seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
    # After ten seconds it would end without waiting for anything.
    Check 'the app ends by itself, and in time' ($ended -and $process.ExitCode -eq 0 -and $seconds -lt 9) "after $seconds s, exit code $(if ($ended) { $process.ExitCode })"
    $said = @(Read-Log 'app.log' | Select-Object -Skip $lines)
    Check 'it has ended the player before' (@($said -match ' wallpaper player on \S+ ended \(').Count -eq 1) ($said -join ' / ')
    $left = @(Wait-Gone $family)
    Check 'nothing of both is left' ($players.Count -eq 1 -and $left.Count -eq 0 -and -not (Get-Player)) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
    Test-NotSeen 'a page after Quit' $colors.web
  }
  'without Show again' = {
    Open-App
    # So neither the kill nor Quit was taken for the user's Stop.
    $before = Wait-Shown 'the wallpaper of the last time' 'Smoke Page' $colors.web
    Push-Tab 'label[for=wpStartup]'
    [void](Wait-For 10 { (Read-Json 'settings.json').wallpapers.atStartup -eq $false })
    Start-Sleep 2
    Check 'switched off: it goes on' ((Wait-State 'Smoke Page' 'on') -and (Get-Player).Id -eq $before.Id) "process $($before.Id), now $((Get-Player).Id), $(Read-Rows)"
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
    [void](Wait-For 20 { -not (Get-Player) })
    $starts = Get-Starts
    Open-App
    Start-Sleep 8
    Check 'after the next start nothing is shown' (-not (Get-Player) -and (Get-Starts) -eq $starts -and @((Read-Tab).rows).Count -eq 0) "$starts starts so far, tab: $(Read-Rows)"
    Push-Tab 'label[for=wpStartup]'
    [void](Wait-For 10 { (Read-Json 'settings.json').wallpapers.atStartup -eq $true })
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
  }
  'two monitors' = {
    # Both players are on the only screen: the one that was put there last covers
    # the other.
    Write-Text $secondMonitor '\\.\display1'
    $env:RGB_STUDIO_SECOND_MONITOR = $secondMonitor
    Open-App
    $env:RGB_STUDIO_SECOND_MONITOR = $null
    Check 'the tab lets the user choose one' (@((Read-Tab).monitors).Count -eq 3) ((Read-Tab).monitors -join ' | ')
    Push-Tab '#wpMonitors button:nth-child(2)'
    Select-Wallpaper 'llpaper'
    $first = Wait-Shown 'first wallpaper' ([IO.Path]::GetFileNameWithoutExtension($pictureFile)) $colors.picture
    Push-Tab '#wpMonitors button:nth-child(3)'
    Select-Wallpaper 'Smoke Page'
    $second = Wait-For 30 { Get-Player | Where-Object { $_.Id -ne $first.Id -and (Get-WallpaperWindow $_.Id) } }
    Push-Tab '#wpMonitors button:nth-child(1)'
    $both = Wait-For 20 { @((Read-Tab).rows | Where-Object { $_.state -eq 'on' }).Count -eq 2 }
    Check 'each has a player of its own' ($first -and $second -and $both -and (Get-Process -Id $first.Id -ErrorAction SilentlyContinue)) "processes $($first.Id) and $($second.Id); $(Read-Rows)"
    if (-not $second) { return }
    Test-Seen 'second wallpaper over the first' $colors.web
    # Their WebView2 has started its own programs by then.
    Start-Sleep 10
    $folders = foreach ($one in $first, $second) {
      Get-WebViews $one.Id | ForEach-Object { if ($_.CommandLine -match '--user-data-dir="?(.+?\\EBWebView)') { $Matches[1] } } | Sort-Object -Unique
    }
    Check 'and each a WebView2 of its own' (@($folders).Count -eq 2 -and @($folders | Sort-Object -Unique).Count -eq 2 -and -not ($folders | Where-Object { $_ -notlike "$browsers\wallpaper-*\*" })) ($folders -join ', ')

    $window = Get-WallpaperWindow $second.Id
    $browser = @(Get-Browser $second.Id)
    Stop-Process -Id $first.Id -Force
    $next = Wait-For 30 { Get-Player | Where-Object { $_.Id -notin $first.Id, $second.Id } }
    $over = Wait-For 30 { Get-WallpaperWindow $next.Id }
    Check 'the first is killed: it is on the desktop again' $over "process $($first.Id), then $($next.Id)"
    Start-Sleep 5
    $left = @($browser | Where-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
    Check 'the first is killed: the second still runs' (Get-Process -Id $second.Id -ErrorAction SilentlyContinue) "process $($second.Id), the first is $($next.Id) now"
    Check 'with the WebView2 it had' ($browser.Count -gt 0 -and $left.Count -eq $browser.Count) "$($left.Count) of $($browser.Count) processes"
    Check 'and with its window' ($window -and (Get-WallpaperWindow $second.Id) -eq $window) $(if ($window) { [Desktop]::Path($window) -join ' < ' })
    # The first one has been put in front of it again.
    if ($over) { [Desktop]::Hide($over) }
    Test-Seen 'second wallpaper' $colors.web
    if ($over) { [Desktop]::Unhide($over) }

    Remove-Item $secondMonitor
    [Desktop]::TellOfMonitors()
    Check 'the second monitor is unplugged: its player ends' (Wait-For 20 { -not (Get-Process -Id $second.Id -ErrorAction SilentlyContinue) }) "left: $((Get-Player).Id)"
    Start-Sleep 3
    Check 'and the first goes on' ((Get-Player).Id -eq $next.Id -and (Get-WallpaperWindow $next.Id)) (Read-Rows)
    Test-Seen 'without the second monitor' $colors.picture
    Write-Text $secondMonitor '\\.\Display1'
    [Desktop]::TellOfMonitors()
    Check 'it is back, with another device name: so is its wallpaper' (Wait-For 30 { @(Get-Player | Where-Object { Get-WallpaperWindow $_.Id }).Count -eq 2 -and @((Read-Tab).rows | Where-Object { $_.state -eq 'on' }).Count -eq 2 }) (Read-Rows)
    # The same one on both, with sound.
    Select-Wallpaper 'Smoke Video'
    Push-Tab 'label[for=wpMuted]'
    $lines = { @((Get-CimInstance Win32_Process -Filter "Name = 'frame-tools.exe'").CommandLine | Where-Object { $_ -match 'run-video' }) }
    [void](Wait-For 30 { @((& $lines) -match '--unmute').Count -and @((Read-Tab).rows | Where-Object { $_.title -eq 'Smoke Video' -and $_.state -eq 'on' }).Count -eq 2 })
    Start-Sleep 3
    $now = & $lines
    Check 'one wallpaper on both: only one of the players has its sound' ($now.Count -eq 2 -and @($now -match '--unmute').Count -eq 1) ($now -join ' / ')
    Push-Tab 'label[for=wpMuted]'
    Push-Tab '#wpStop'
    Check 'Stop all ends both' (Wait-For 20 { -not (Get-Player) }) (Invoke-Page $page "document.querySelector('#wpNowRows').textContent")
    Test-Console
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
  }
  # Whoever had "Show adult content" on in 1.4 has all three age ratings on now. The
  # list isn't opened with that here.
  'the switch of 1.4' = {
    [void](Wait-For 10 { -not (Get-App) })
    $file = Join-Path $data 'settings.json'
    $was = [IO.File]::ReadAllText($file)
    $read = { @(Invoke-Page $page "[...document.querySelectorAll('#wbSide input[name=ratings]:checked')].map((i) => i.value)" | ConvertFrom-Json | ForEach-Object { $_ }) -join ', ' }
    try {
      $settings = $was | ConvertFrom-Json
      $settings.PSObject.Properties.Remove('wallpaperFilters')
      $settings | Add-Member workshopAdult $true -Force
      Write-Text $file ($settings | ConvertTo-Json -Depth 20)
      Open-App
      [void](Wait-For 10 { (& $read) -eq 'Everyone, Questionable, Mature' })
      $found = & $read
      Check 'it was on: the filters start with all three' ($found -eq 'Everyone, Questionable, Mature') $found
    } finally {
      Close-Page $page
      $global:page = $null
      if ($app) { Stop-Process -Id $app.ProcessId -Force -ErrorAction SilentlyContinue }
      [void](Wait-For 10 { -not (Get-App) })
      Write-Text $file $was
    }
  }
  'Browse Workshop' = {
    [void](Wait-For 10 { -not (Get-App) })
    Open-App
    Show-Browser 'My wallpapers'
    Watch-Answers
    Show-View 'browse'
    $script:list = Wait-Answer 'the first page' 0
    if (-not $list) { Use-MadeUpList; return }
    $now = Read-Browse
    Check 'at least 20 wallpapers are shown' (@($now.ids).Count -ge 20) "$(@($now.ids).Count), the first are $($now.ids[0..2] -join ', ')"
    $pictures = @(Invoke-Page $page 'Object.values(smokePictures)' | ConvertFrom-Json | ForEach-Object { $_ })
    Check 'most of them have a picture' (@($pictures | Where-Object { $_ }).Count -gt 0.5 * @($now.ids).Count) "$(@($pictures | Where-Object { $_ }).Count) of $(@($now.ids).Count)"
    Test-Pictures 'the first page'
    # Else what is asked from here would excuse a picture that the page could have.
    $shown = Invoke-Page $page "[...document.querySelectorAll('#wbGrid img')].filter((i) => i.complete && i.naturalWidth).map((i) => i.src)[0] || null" | ConvertFrom-Json
    if ($shown) {
      $why = Get-PictureTrouble $shown
      if ($why) { Write-Host "::warning title=Steam::Steam's picture host answers the app, but not this script, so a missing picture would go unnoticed: $why" }
      else { Note 'the picture host gives this script the same picture' }
    }
    Save-Screenshot (Join-Path $Out 'browse.png')
    # So that the look at the screen means something.
    [void](Invoke-Page $page "document.querySelectorAll('#wbGrid img').forEach((i) => { i.style.visibility = 'hidden' })")
    Start-Sleep 1
    $seen = Measure-Pictures
    [void](Invoke-Page $page "document.querySelectorAll('#wbGrid img').forEach((i) => { i.style.visibility = '' })")
    if ($shown) { Check 'without its picture a place would be found empty' ($seen.All -gt 0 -and $seen.Full -eq 0) $seen.Text }
    Show-Browser 'Browse Workshop, first page'
  }
  'searching and scrolling' = {
    if (-not $list) { Note 'not without a list from Steam'; return }
    $first = Read-Browse
    $type = { param($text) [void](Invoke-Page $page "(() => { const s = document.querySelector('#wbSearch'); s.value = '$text'; s.dispatchEvent(new Event('input', { bubbles: true })); })()") }
    $asked = @($first.answers).Count
    & $type 'rain'
    if (Wait-Answer 'a search' $asked) {
      $now = Wait-For 10 { $one = Read-Browse; if (@($one.ids).Count) { $one } }
      $same = @($now.ids | Where-Object { $first.ids -contains $_ })
      Check 'a search brings another list' ($now.answers[-1].search -eq 'rain' -and @($now.ids).Count -gt 0 -and $same.Count -lt 0.5 * @($now.ids).Count) "$(@($now.ids).Count) wallpapers, $($same.Count) of them were in the first list"
    }
    $asked = @((Read-Browse).answers).Count
    & $type ''
    if (-not (Wait-Answer 'back to the first list' $asked)) { return }
    [void](Wait-For 10 { @((Read-Browse).ids).Count -ge 20 })

    # A view at a time, each until its pictures are there.
    $most = 0; $widest = 0; $steps = 0; $undrawn = 0
    while ($steps -lt 40) {
      $now = Wait-Pictures 20
      $undrawn += $now.inView - $now.drawn
      $most = [math]::Max($most, $now.pictures); $widest = [math]::Max($widest, $now.inView)
      if ($now.error -or $now.last -ge 100) { break }
      [void](Invoke-Page $page "(() => { const grid = document.querySelector('#wbGrid'); grid.scrollTop += grid.clientHeight })()")
      $steps++
    }
    $pages = @($now.answers | Select-Object -Skip $asked)
    if ($now.error) {
      Check 'scrolling: Steam''s answers can be read' (-not $pages[-1].unreadable) $pages[-1].error
      Write-Host "::warning title=Steam::Steam stopped answering at page $($pages[-1].page), so scrolling was only tried up to there: $($pages[-1].error)"
    } else { Check 'scrolling brings at least 100 wallpapers' (@($now.ids).Count -ge 100 -and $now.last -ge 100) "$(@($now.ids).Count) after $steps views, the last one seen is number $($now.last), $undrawn places without a picture" }
    Check 'each page is asked for once, and in order' ($pages.Count -gt 1 -and ($pages.page -join ' ') -eq ((1..$pages.Count) -join ' ')) "pages $($pages.page -join ', '), after $($pages.ms -join ', ') ms, with $($pages.items -join ', ') items"
    Check 'no wallpaper is there twice' (@($now.ids | Sort-Object -Unique).Count -eq @($now.ids).Count) "$(@($now.ids).Count) wallpapers"
    Check 'only the pictures near the view are kept' (($most -gt 0 -or (Test-HasPictures 'scrolling' $now)) -and $most -le 3 * $widest) "at most $most at once, up to $widest in view"
    Show-Browser "Browse Workshop, $(@($now.ids).Count) wallpapers scrolled through, $($now.pictures) pictures"
    Save-Screenshot (Join-Path $Out 'browse-scrolled.png')
  }
  'Browse Workshop in the tray' = {
    $window = Get-Window $app.ProcessId
    # The page goes after 20 seconds otherwise.
    [void](Invoke-Page $page 'rgb.win.keepPage(true)')
    foreach ($button in 'winClose', 'winMin') {
      $before = if ($list) { Wait-Pictures } else { Read-Browse }
      Check "${button}: before, the page is in view" (-not $before.hidden -and $before.focus) "$($before.pictures) pictures, hidden $($before.hidden), focus $($before.focus)"
      Push-InPage $page "#$button"
      [void](Wait-For 10 { -not [Native]::IsWindowVisible($window) })
      [void](Wait-For 10 { $one = Read-Browse; $one.hidden -and $one.pictures -eq 0 })
      $now = Read-Browse
      Check "${button}: the page knows that it can't be seen" ($now.hidden -and -not [Native]::IsWindowVisible($window)) "window visible $([Native]::IsWindowVisible($window)), document.hidden $($now.hidden)"
      if ($list) { Check "${button}: it has given its pictures back" ((Test-HasPictures "$button, before" $before) -and $now.pictures -eq 0) "$($before.pictures) before, $($now.pictures) now" }
      if ($button -eq 'winClose') {
        foreach ($seconds in 5, 25) { Start-Sleep $seconds; Show-Browser "in the tray, $seconds s more" }
        Check "${button}: nothing is asked meanwhile" (@((Read-Browse).answers).Count -eq @($before.answers).Count) "$(@($before.answers).Count) answers before, $(@((Read-Browse).answers).Count) now"
      }
      [void](Start-App $exe)
      [void](Wait-For 20 { [Native]::IsWindowVisible($window) })
      $back = Wait-For 10 { $one = Read-Browse; if (-not $one.hidden -and $one.focus) { $one } }
      Check "${button}: the window is back, and the keyboard goes to the page" $back "document.hidden $((Read-Browse).hidden), focus $((Read-Browse).focus)"
      Check "${button}: with the same wallpapers in view" ((Read-Browse).last -eq $before.last -and @((Read-Browse).ids).Count -eq @($before.ids).Count) "number $($before.last) was the last in view, now $((Read-Browse).last)"
      if ($list) { Test-Pictures "$button, back" }
      Test-Colors "$button, back" $window
    }
    Show-Browser 'back in view'
    [void](Invoke-Page $page 'rgb.win.keepPage(false)')
  }
  'filters and the best match' = {
    if (-not $list) { Note 'not without a list from Steam'; return }
    # Each change asks Steam for another list, once the user has stopped for a moment.
    $ask = { param($what, $script)
      $asked = @((Read-Browse).answers).Count
      [void](Invoke-Page $page $script)
      Wait-Answer $what $asked
    }
    $kinds = { @(Invoke-Page $page "[...document.querySelectorAll('#wbGrid .wp-card')].map((c) => c.querySelector('.wp-kind').textContent.split(' ')[0])" | ConvertFrom-Json | ForEach-Object { $_ }) }
    $titles = { @(Invoke-Page $page "[...document.querySelectorAll('#wbGrid .wp-title')].map((t) => t.textContent)" | ConvertFrom-Json | ForEach-Object { $_ }) }
    $sum = { param($of) ($of | Group-Object | ForEach-Object { "$($_.Name) x$($_.Count)" }) -join ', ' }
    $type = { param($text) "(() => { const s = document.querySelector('#wbSearch'); s.value = '$text'; s.dispatchEvent(new Event('input', { bubbles: true })); })()" }
    if ((Invoke-Page $page "document.querySelector('#wbSide').hidden") -eq 'true') { Push-Tab '#wbFold' }
    $before = & $kinds
    $done = & {
      if (-not (& $ask 'a search without filters' (& $type 'rain'))) { return }
      $all = (Read-Browse).answers[-1].count
      if (-not (& $ask 'only scenes' "document.querySelectorAll('#wbSide input[name=types]:checked').forEach((i) => { if (i.value !== 'Scene') i.click() })")) { return }
      [void](Wait-For 10 { @(& $kinds).Count })
      $now = Read-Browse
      $sort = Invoke-Page $page "document.querySelector('#wbSort').selectedOptions[0].textContent" | ConvertFrom-Json
      Check 'what is searched for is sorted by the best match' ($sort -eq 'Best match' -and ($now.answers[-1].asked | ConvertFrom-Json).sort -eq 'match') "$sort, asked for: $($now.answers[-1].asked)"
      $found = & $kinds
      Check 'only scenes are shown, as was chosen' (@($found).Count -gt 0 -and -not ($found | Where-Object { $_ -ne 'Scene' })) "$(& $sum $found); without filters it began with: $(& $sum $before)"
      Check 'and Steam has fewer of them' ($now.answers[-1].count -lt $all) "$($now.answers[-1].count) of $all"
      $named = @(& $titles | Where-Object { $_ -match 'rain' })
      Check 'they are about what was searched for' ($named.Count -ge 0.25 * @($found).Count) "$($named.Count) of $(@($found).Count) have it in their name: $(($named | Select-Object -First 4) -join ' | ')"
      $saved = (Read-Json 'settings.json').wallpaperFilters.browse
      Check 'the choice is saved' ((@($saved.types) -join ' ') -eq 'Scene') ($saved | ConvertTo-Json -Compress)
      Save-Screenshot (Join-Path $Out 'browse-filters.png')
      if (-not (& $ask 'the filters reset' "document.querySelector('#wbSide .wf-reset').click()")) { return }
      [void](Wait-For 10 { @(& $kinds).Count })
      # Steam doesn't count quite the same each time.
      $anew = (Read-Browse).answers[-1].count
      Check 'after Reset there are about as many as before' ($anew -gt $now.answers[-1].count -and [math]::Abs($anew - $all) -le 0.1 * $all) "$anew, without filters it was $all"
      if (-not (& $ask 'nothing is searched for any more' (& $type ''))) { return }
      Check 'and the best match is no choice any more' (-not (Invoke-Page $page "[...document.querySelector('#wbSort').options].map((o) => o.value)" | ConvertFrom-Json | ForEach-Object { $_ } | Where-Object { $_ -eq 'match' })) (Invoke-Page $page "document.querySelector('#wbSort').value")
      $true
    }
    if (-not $done) {
      # What comes next needs something to click.
      $script:list = $null
      Use-MadeUpList
    }
  }
  # As Steam would do it, one step after the other. What it "downloads" is made up.
  'a wallpaper from Steam' = {
    [void](Invoke-Page $page "document.querySelector('#wbGrid').scrollTop = 0")
    $id, $other = @((Read-Browse).ids | Where-Object { (Get-Badge $_).badge -eq 'Subscribe' } | Select-Object -First 2)
    if (-not $other) { throw 'no two wallpapers to try' }
    Push-Card $id
    # Subscribing fails, as this Wallpaper Engine has nothing to talk to Steam with. Then
    # Steam would be opened.
    [void](Wait-For 40 { (Get-Badge $id).why -like "*Steam isn't installed on this PC." })
    $now = Get-Badge $id
    Check 'without Steam the wallpaper says so' ($now.why -like "*Steam isn't installed on this PC." -and $now.badge -eq 'Subscribe') "$($now.why) $($now.badge)"

    New-Steam
    Start-Process $steamExe '-- steam://try' -Wait
    Check 'the made-up Steam can tell admin rights' ((Get-SteamStarts) -join '|' -eq '-- steam://try, integrity level 12288, admin True') (Get-SteamStarts)
    Remove-Item $steamStarts -ErrorAction SilentlyContinue
    Push-Card $id
    [void](Wait-For 60 { Get-SteamStarts })
    Check 'a click opens it in Steam, with the right address and not as admin' ((Get-SteamStarts) -join '|' -eq "-- steam://url/CommunityFilePage/$id, integrity level 8192, admin False") (Get-SteamStarts)
    Check 'it says that it waits for Steam' (Wait-For 5 { (Get-Badge $id).badge -eq 'Waiting for Steam' }) (Get-Badge $id).badge

    # All that it takes to play them is there from the start, but Steam says that it
    # isn't done.
    foreach ($one in $id, $other) {
      $folder = New-WorkshopItem $steam $one @{ title = "From Steam $one"; type = 'web'; file = 'index.html' }
      Write-Text (Join-Path $folder 'index.html') "<!doctype html><title>Smoke</title><body style=`"margin:0;background:rgb($($colors.steam.R),$($colors.steam.G),$($colors.steam.B))`">"
    }
    Write-SteamItems $id, $other
    Test-NotYet 'subscribed to, not finished' $id $other
    $downloads = Join-Path $steam 'steamapps\workshop\downloads\431960'
    foreach ($one in $id, $other) { Write-Text (Join-Path $downloads "$one\music.mp3") 'half' }
    Write-SteamItems $id, $other -Installed
    Test-NotYet 'a part still in downloads' $id $other

    foreach ($one in $id, $other) { Remove-Item -LiteralPath (Join-Path $downloads $one) -Recurse -Force }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    Check 'finished: it says Play, without a click' (Wait-For 20 { (Get-Badge $id).badge -eq 'Play' }) "'$((Get-Badge $id).badge)' after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s"
    Show-View 'mine'
    Update-Library
    Show-View 'browse'
    Check 'and so does the other one, after a new look' (Wait-For 10 { (Get-Badge $other).badge -eq 'Play' }) (Get-Badge $other).badge
    Push-Card $id
    [void](Wait-Shown 'from Steam' "From Steam $id" $colors.steam)
    [void](Test-Player 'from Steam')
    Check 'its place in Browse Workshop says that it plays' (Wait-For 10 { (Get-Badge $id).badge -eq 'Playing' }) (Get-Badge $id).badge
    Check 'Steam was opened only once for all that' ((Get-SteamStarts).Count -eq 1) (Get-SteamStarts)
    Push-Tab '#wpStop'
    [void](Wait-For 20 { -not (Get-Player) })

    # One that Steam has finished, but that is made of another one that isn't there.
    $odd = @((Read-Browse).ids | Where-Object { $_ -notin $id, $other -and (Get-Badge $_).badge -eq 'Subscribe' })[0]
    $say = { $one = Get-Badge $odd; "badge '$($one.badge)', reason '$($one.why)'" }
    Push-Card $odd
    [void](Wait-For 40 { (Get-Badge $odd).badge -eq 'Waiting for Steam' })
    [void](New-WorkshopItem $steam $odd @{ title = "From Steam $odd"; dependency = '2999999999' })
    Write-SteamItems $id, $other, $odd -Installed
    $why = 'The wallpaper this preset is based on isn''t installed.'
    Check 'finished, but it can''t be played: its card says why' (Wait-For 20 { $one = Get-Badge $odd; $one.why -eq $why -and $one.badge -eq 'Open in Steam' }) (& $say)
    Check 'and can still be clicked' (Wait-For 5 { (Invoke-Page $page "document.querySelector('#wbGrid .wp-card[data-id=`"$odd`"] .wp-play').getAttribute('aria-disabled')") -eq 'null' }) (& $say)
    Save-Screenshot (Join-Path $Out 'browse-why.png')
    $again = { Show-View 'mine'; Update-Library; Show-View 'browse' }
    & $again
    Check 'My wallpapers says the same' (@(Get-Cards | Where-Object { $_.title -eq "From Steam $odd" -and -not $_.can -and $_.why -eq $why }).Count -eq 1 -and (Get-Badge $odd).why -eq $why) (& $say)
    Write-Text (Join-Path (New-WorkshopItem $steam '2999999999' @{ title = 'Smoke Base'; type = 'web'; file = 'index.html' }) 'index.html') '<!doctype html><title>Smoke</title>'
    & $again
    Check 'the other one is there too: it says Play, and no reason any more' (Wait-For 10 { $one = Get-Badge $odd; $one.why -eq '' -and $one.badge -eq 'Play' }) (& $say)

    $notes = { (Read-Tab).notes }
    Check 'with Wallpaper Engine nothing is said about it' ((& $notes) -eq '') (& $notes)
    Rename-Item "$engine\assets" 'assets-away'
    & $again
    Check 'without it Browse Workshop says so' ((Wait-For 10 { (& $notes) -eq 'wbNoEngine' })) "$(& $notes): $(Invoke-Page $page "document.querySelector('#wbNoEngine').textContent")"
    Rename-Item "$engine\assets-away" 'assets'
    Test-Console
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
  }
  # The same without leaving the app: this Wallpaper Engine has something to talk to
  # Steam with, though a made-up one. It says what Steam would say, and the files come
  # from here.
  'one click' = {
    Stop-App
    New-Item -ItemType Directory -Force -Path (Join-Path $engine 'bin') | Out-Null
    Copy-Item $SteamDll (Join-Path $engine 'bin\steam_api64.dll')
    Remove-Item $steamStarts, $steamCalls, $steamDoes -ErrorAction SilentlyContinue
    Open-App
    $id, $preset, $base = Open-Browse 'one click' 3
    $card = "#wbGrid .wp-card[data-id=`"$id`"]"
    $say = { param($of) $one = Get-Badge $of; "badge '$($one.badge)', reason '$($one.why)', Steam was asked for: $((Get-SteamCalls) -join ' | ')" }

    Watch-Card $id
    Push-Card $id
    $helper = Test-Helper 'subscribing'
    Check 'the download is finished, as far as Steam says' (Wait-For 40 { (Get-Badge $id).badge -like 'Finishing*' }) (& $say $id)
    $said = Get-CardSaid
    $percents = @($said | ForEach-Object { if ($_ -match '^Downloading (\d+)%$') { [int]$Matches[1] } })
    Check 'the card has told all of it' ($said[0] -like 'Subscribing*' -and $percents.Count -gt 1 -and -not (Compare-Object $percents @($percents | Sort-Object) -SyncWindow 0) -and $said[-1] -like 'Finishing*') ($said -join ', ')
    Check 'Steam was asked for that wallpaper, and for nothing else' (((Get-SteamCalls) -join '|') -eq "InitFlat 431960 431960|SubscribeItem v021 $id") ((Get-SteamCalls) -join ' | ')
    Start-Sleep 4
    Check 'without its files the card doesn''t say Play' ((Get-Badge $id).badge -like 'Finishing*') (& $say $id)
    Test-NoHelper 'nothing more to do' 30
    Check 'it has said goodbye to Steam' ((Get-SteamCalls)[-1] -eq 'Shutdown') ((Get-SteamCalls) -join ' | ')
    Complete-Item $id @{ title = "From Steam $id"; type = 'web'; file = 'index.html' } "<!doctype html><title>Smoke</title><body style=`"margin:0;background:rgb($($colors.steam.R),$($colors.steam.G),$($colors.steam.B))`">"
    Check 'with them it says Play' (Wait-For 20 { (Get-Badge $id).badge -eq 'Play' }) (& $say $id)
    $mine = { @(Get-Cards | ForEach-Object { $_.title }) }
    Show-View 'mine'
    Check 'and is in My wallpapers' (Wait-For 10 { (& $mine) -contains "From Steam $id" }) ((& $mine) -join ', ')
    Show-View 'browse'
    Push-Card $id
    [void](Wait-Shown 'one click' "From Steam $id" $colors.steam)

    # The other way, while it plays.
    $box = { Invoke-Page $page "(document.querySelector('$card .ws-ask') || {}).textContent || ''" | ConvertFrom-Json }
    Push-OnCard $id '.ws-leave'
    $asks = Wait-For 5 $box
    Check 'Unsubscribe asks first' ($asks -match '(?s)^Unsubscribe from .*\?Steam deletes its files from this PC\. It stops playing\.KeepUnsubscribe$') $asks
    Save-Screenshot (Join-Path $Out 'browse-unsubscribe.png')
    Push-OnCard $id '.ws-ask .btn'
    Start-Sleep 2
    Check 'Keep changes nothing' (-not (& $box) -and (Get-Badge $id).badge -eq 'Playing' -and (Get-Player) -and -not ((Get-SteamCalls) -match '^Unsub')) (& $say $id)
    Push-OnCard $id '.ws-leave'
    [void](Wait-For 5 $box)
    $plays = Get-Player
    [void]$plays.Handle # or Windows forgets when it ended
    Push-OnCard $id '.ws-ask .btn.secondary'
    # This one only lives for some seconds.
    [void](Test-Helper 'unsubscribing')
    $asked = Wait-For 20 { if ((Get-SteamCalls) -contains "UnsubscribeItem v021 $id") { (Get-Item $steamCalls).LastWriteTime } }
    Check 'the answer Unsubscribe does it' $asked (& $say $id)
    $ended = if ($plays.HasExited) { $plays.ExitTime }
    Check 'and what plays has ended before' ($asked -and $ended -and $ended -le $asked -and -not (Get-Player)) `
      "$(if ($ended -and $asked) { "$([math]::Round(($asked - $ended).TotalMilliseconds)) ms before" } else { 'not seen' }), $(@(Get-Player).Count) players now"
    # As Steam does it, a moment later.
    $folder = Join-Path $steam "$workshop\$id"
    Remove-Item -LiteralPath $folder -Recurse -Force
    Write-SteamItems (Get-ChildItem (Join-Path $steam $workshop) -Name) -Installed
    Check 'its files are gone: the card says Subscribe again' (Wait-For 30 { $one = Get-Badge $id; $one.badge -eq 'Subscribe' -and $one.why -eq '' }) (& $say $id)
    $kept = (Read-Json 'settings.json').wallpapers
    Check 'it isn''t kept for the next start' (($kept.monitors | ConvertTo-Json -Compress) -notmatch $id) ($kept.monitors | ConvertTo-Json -Compress)
    Show-View 'mine'
    Check 'and is out of My wallpapers, where the others still are' (Wait-For 10 { $left = & $mine; $left -contains 'Smoke Page' -and $left -notcontains "From Steam $id" }) ((& $mine) -join ', ')
    Show-View 'browse'

    # One that is made of another one. Its card leads to that, by the number, which
    # Steam has to know.
    Push-Card $preset
    [void](Wait-For 40 { (Get-Badge $preset).badge -like 'Finishing*' })
    Complete-Item $preset @{ title = "From Steam $preset"; dependency = $base; preset = @{ shade = (Get-Parts $colors.preset) } }
    $offers = { Invoke-Page $page "(() => { const b = document.querySelector('#wbGrid .wp-card[data-id=`"$preset`"] .ws-needs'); return b && !b.hidden ? b.textContent : '' })()" | ConvertFrom-Json }
    $button = Wait-For 20 $offers
    Check 'a preset without what it is made of: its card says so, and shows the way' ($button -eq 'Show the one it needs' -and (Get-Badge $preset).why -like '*is based on isn''t installed.') "button '$button', $(& $say $preset)"
    $asked = @((Read-Browse).answers).Count
    Push-OnCard $preset '.ws-needs'
    if (Wait-Answer 'the one it needs' $asked) {
      [void](Wait-For 10 { @((Read-Browse).ids).Count })
      $now = Read-Browse
      Check 'a click brings exactly that one, and doesn''t subscribe to it yet' (($now.ids -join ' ') -eq $base -and $now.answers[-1].search -eq $base -and (Get-Badge $base).badge -eq 'Subscribe') "$($now.ids -join ', '), asked for $($now.answers[-1].search), $(& $say $base)"
      Check 'below it the page says what it is for, with a way back' ($now.foot -match 'is based on this one\.' -and ($now.buttons -join ', ') -eq 'Go back') $now.foot
      Push-Card $base
      [void](Wait-For 40 { (Get-Badge $base).badge -like 'Finishing*' })
      Check 'which is subscribed to as any other' ((Get-SteamCalls) -contains "SubscribeItem v021 $base") (& $say $base)
      Complete-Item $base @{ title = "From Steam $base"; type = 'web'; file = 'index.html'
        general = @{ properties = @{ shade = @{ type = 'color'; text = 'Shade'; order = 1; value = (Get-Parts $colors.web) } } } } $shadePage
      Check 'it says Play then' (Wait-For 20 { (Get-Badge $base).badge -eq 'Play' }) (& $say $base)
      Show-View 'mine'
      [void](Wait-For 10 { Get-Cards | Where-Object { $_.title -eq "From Steam $preset" -and $_.can } })
      Select-Wallpaper "From Steam $preset"
      [void](Wait-Shown 'the preset' "From Steam $preset" $colors.preset)
      Push-Tab '#wpStop'
      [void](Wait-For 20 { -not (Get-Player) })
    }
    Check 'Steam was never opened for all that' (@(Get-SteamStarts).Count -eq 0) (Get-SteamStarts)
    Test-Console
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
  }
  # Steam does nothing of what it is asked for, so the helper is still at work when the
  # app ends.
  'the app ends while Steam is asked' = {
    Stop-App
    Write-Text $steamDoes 'ignores'
    Open-App
    $id = Open-Browse 'before the app is killed' 1
    Push-Card $id
    $helper = Test-Helper 'before the app is killed'
    # So it can't notice by itself that nobody talks to it any more.
    if ($helper) { [Desktop]::Suspend($helper.ProcessId) }
    Close-Page $page
    Stop-Process -Id $app.ProcessId -Force
    Test-NoHelper 'the app was killed, and the helper couldn''t end by itself' 20

    [void](Wait-For 10 { -not (Get-App) })
    Open-App
    $id = Open-Browse 'before Quit' 1
    Push-Card $id
    $helper = Test-Helper 'before Quit'
    $helper = if ($helper) { Get-Process -Id $helper.ProcessId -ErrorAction SilentlyContinue }
    if ($helper) { [void]$helper.Handle }
    Close-Page $page
    $process = Get-Process -Id $app.ProcessId
    [void]$process.Handle # or Windows forgets its exit code
    $quit = Push-Quit
    if ($quit) {
      $watch = [Diagnostics.Stopwatch]::StartNew()
      $ended = $process.WaitForExit(15000)
      Check 'the app ends in time' ($ended -and $process.ExitCode -eq 0 -and $watch.Elapsed.TotalSeconds -lt 9) "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s, exit code $(if ($ended) { $process.ExitCode })"
      Test-NoHelper 'Quit' 5
      # By itself it would end after half a minute.
      $gone = if ($helper -and $helper.HasExited) { $helper.ExitTime }
      Check 'and was still at work when Quit was clicked' ($gone -gt $quit) "clicked at $($quit.ToString('HH:mm:ss.fff')), it ended at $(if ($gone) { $gone.ToString('HH:mm:ss.fff') })"
    } else { Stop-Process -Id $app.ProcessId -Force }
    Remove-Item $steamDoes
  }
  # GitHub answers the runners' shared addresses with 403 now and then.
  'the log' = { Test-AppLog 0 'log of the wallpaper player on \S+: wallpaper-[0-9a-f]{16}(-2)?$|wallpaper player (started on \S+: \w+(, Workshop \d+)?(, with(out)? --high-perf)?|on \S+ ended( by itself)? \((code -?\d+|no code)\))$|wallpaper on \S+ failed: |update check failed: HTTP 403$|Steam wasn''t opened: Steam isn''t installed on this PC\.$|steam helper: Wallpaper Engine''s folder lacks the file that RGB Studio needs to talk to Steam\.$|workshop: (?!can''t read |none of |Steam''s )' }
}
# The parts of a player's WebView2 that show the page: the browser and those that
# draw. Others come and go.
function Get-Browser([int]$id) {
  @(Get-WebViews $id | Where-Object { $_.CommandLine -notmatch '--type=' -or $_.CommandLine -match '--type=(renderer|gpu-process)' })
}

foreach ($name in $parts.Keys) {
  Start-Case $name
  try { & $parts[$name] }
  catch {
    Check 'went through to the end' $false "$_ $($_.ScriptStackTrace)"
    if ($page) { try { Note (Read-Tab | ConvertTo-Json -Depth 4 -Compress) } catch { } }
    try { Save-Screenshot (Join-Path $Out "failed-$($name -replace '\W+', '-').png") } catch { }
  }
}
Write-Host '  app.log:'
Show-Log 'app.log'
Show-PlayerLogs
Copy-Item (Join-Path $data '*.log') $Out
Stop-Everything
Complete-Tests $Out
