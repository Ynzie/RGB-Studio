# Plays a wallpaper on a real Windows: the bundled player, started by the app as
# the user at the desktop and not as admin. For a throwaway machine with admin
# rights only: it refuses to run unless CI is "true".
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-wallpaper.ps1 `
#     -New <new setup> -Smoke <rgb-studio.exe made with --features smoke-test> -Out <folder for pictures and logs>
#
# The app's exe is replaced by the one of the test build (app\src\smoke.rs), which
# plays the pictures in RGB_STUDIO_WALLPAPER.
param(
  [Parameter(Mandatory)][string]$New,
  [Parameter(Mandatory)][string]$Smoke,
  [Parameter(Mandatory)][string]$Out
)
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }
. (Join-Path $PSScriptRoot 'smoke-common.ps1')

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Desktop {
  delegate bool OnWindow(IntPtr window, IntPtr more);
  [DllImport("user32.dll")] static extern bool EnumWindows(OnWindow each, IntPtr more);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, OnWindow each, IntPtr more);
  [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr window, out int pid);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window, uint which);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int max);
  [DllImport("user32.dll")] static extern IntPtr GetShellWindow();
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern bool ShowWindowAsync(IntPtr window, int how);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int what, IntPtr into, int size, out int needed);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthority(IntPtr sid, int index);

  static void Must(bool done) { if (!done) throw new Win32Exception(); }
  // 8192 is medium, as every program of a user has it, 12288 is high (admin).
  public static int Integrity(int pid) {
    IntPtr process = OpenProcess(0x1000, false, pid), token = IntPtr.Zero, into = Marshal.AllocHGlobal(200); // PROCESS_QUERY_LIMITED_INFORMATION
    try {
      Must(process != IntPtr.Zero);
      Must(OpenProcessToken(process, 8, out token)); // TOKEN_QUERY
      int needed;
      Must(GetTokenInformation(token, 25, into, 200, out needed)); // TokenIntegrityLevel
      IntPtr sid = Marshal.ReadIntPtr(into);
      return Marshal.ReadInt32(GetSidSubAuthority(sid, Marshal.ReadByte(GetSidSubAuthorityCount(sid)) - 1));
    } finally { Marshal.FreeHGlobal(into); CloseHandle(token); CloseHandle(process); }
  }

  // The process that has the desktop, or 0.
  public static int Shell() { int pid; GetWindowThreadProcessId(GetShellWindow(), out pid); return pid; }

  static string Name(IntPtr window) { var text = new StringBuilder(200); GetClassName(window, text, 200); return text.ToString(); }
  public static IntPtr[] WindowsOf(int pid) {
    var all = new List<IntPtr>();
    OnWindow each = (window, more) => {
      int owner; GetWindowThreadProcessId(window, out owner);
      if (owner == pid) all.Add(window);
      return true;
    };
    EnumWindows((window, more) => { each(window, more); EnumChildWindows(window, each, IntPtr.Zero); return true; }, IntPtr.Zero);
    return all.ToArray();
  }
  // The classes of a window and of all that it is in, the outermost last.
  public static string[] Path(IntPtr window) {
    var names = new List<string>();
    for (; window != IntPtr.Zero; window = GetAncestor(window, 1)) names.Add(Name(window)); // GA_PARENT
    return names.ToArray();
  }
  // Hides what is in front of the desktop, and says what that was.
  public static string[] Clear() {
    var names = new List<string>();
    EnumWindows((window, more) => {
      string name = Name(window);
      if (IsWindowVisible(window) && name != "Progman" && name != "WorkerW" && name != "Shell_TrayWnd") {
        names.Add(name); ShowWindowAsync(window, 0); // SW_HIDE
      }
      return true;
    }, IntPtr.Zero);
    return names.ToArray();
  }
  public static void Hide(IntPtr window) { ShowWindowAsync(window, 0); }
}
'@

$New = (Resolve-Path $New).Path
$Smoke = (Resolve-Path $Smoke).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$exe = Join-Path $ownFolder 'RGB Studio.exe'
$player = Join-Path $ownFolder 'resources\bin\frame-rust\frame-tools.exe'
$wallpaper = Join-Path $env:PUBLIC 'Pictures\my wallpaper.png'
$pink = [Drawing.Color]::FromArgb(230, 20, 120)
$secondWallpaper = Join-Path $env:PUBLIC 'Pictures\second wallpaper.png'
$green = [Drawing.Color]::FromArgb(20, 170, 90)

function Get-Player { Get-Process 'frame-tools' -ErrorAction SilentlyContinue }
# Its window, once that is in one of the desktop's.
function Get-WallpaperWindow([int]$id) {
  [Desktop]::WindowsOf($id) | Where-Object { [Native]::IsWindowVisible($_) -and [Desktop]::Path($_)[1] -match '^(Progman|WorkerW)$' } | Select-Object -First 1
}
# Waits until nothing of a family runs any more, its console hosts included.
# Gives the names of those that stayed.
function Wait-Gone($family) {
  $running = { $family | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } }
  [void](Wait-For 20 { -not (& $running) })
  & $running | ForEach-Object { $_.Name }
}
# The parts of a player's WebView2 that show the page: the browser and those that
# draw. Others come and go.
function Get-Browser([int]$id) {
  @(Get-WebViews $id | Where-Object { $_.CommandLine -notmatch '--type=' -or $_.CommandLine -match '--type=(renderer|gpu-process)' })
}
# How much of the screen is in a wallpaper's color, in percent.
function Get-Share($wanted) {
  $file = Join-Path $Out 'wallpaper.png'
  Save-Screenshot $file
  $picture = New-Object Drawing.Bitmap $file
  $count = 0; $all = 0
  for ($y = 0; $y -lt $picture.Height; $y += 8) {
    for ($x = 0; $x -lt $picture.Width; $x += 8) {
      $color = $picture.GetPixel($x, $y); $all++
      if ([math]::Abs($color.R - $wanted.R) + [math]::Abs($color.G - $wanted.G) + [math]::Abs($color.B - $wanted.B) -lt 12) { $count++ }
    }
  }
  $picture.Dispose()
  [math]::Round(100 * $count / $all)
}

# On an ordinary PC Explorer has no admin rights. On the runners it has: their
# user is an administrator from whom Windows takes nothing away. Windows lets no
# program put its window into one of a program with more rights, so the player
# would be refused there. The desktop gets what is left of its rights elsewhere.
function Stop-Desktop {
  # Or Windows starts it again by itself, with all its rights.
  Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' AutoRestartShell 0
  Get-Process explorer -ErrorAction SilentlyContinue | Stop-Process -Force
  [void](Wait-For 20 { -not (Get-Process explorer -ErrorAction SilentlyContinue) -and [Desktop]::Shell() -eq 0 })
}
function Start-Desktop {
  # The first one may crash or lose its desktop after some seconds, as other parts
  # of the old one are still ending. A player that was started for it is gone by the
  # time the next one is there.
  foreach ($try in 1..5) {
    $id = Start-WithoutAdmin "$env:SystemRoot\explorer.exe"
    if ((Wait-For 20 { [Desktop]::Shell() -eq $id }) -and -not (Wait-For 15 { [Desktop]::Shell() -ne $id })) { return $id }
    Note "Explorer didn't stay, try $try"
    Get-Process explorer -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep 2
  }
  throw "Explorer doesn't run without admin rights"
}

$parts = [ordered]@{
  'install' = {
    $code = Invoke-Setup $New '/S'
    Check 'installed' ($code -eq 0 -and (Test-Path $exe)) "exit code $code, $setupSeconds s"
    $files = @(Get-ChildItem (Split-Path -Parent $player) -Recurse -File)
    Check 'the player is there, with its license and notices' ((($files.Name | Sort-Object) -join ' ') -eq 'frame-tools.exe libmpv-2.dll LICENSE.txt THIRD_PARTY_NOTICES.txt') `
      (($files | ForEach-Object { '{0} {1:N0}' -f $_.Name, $_.Length }) -join ', ')
    Check 'the shipped exe can''t be told to play something' (-not (Select-String -LiteralPath $exe -Pattern 'RGB_STUDIO_WALLPAPER' -SimpleMatch -Quiet)) 'searched the exe'
    Check 'the test build can (so the search works)' (Select-String -LiteralPath $Smoke -Pattern 'RGB_STUDIO_WALLPAPER' -SimpleMatch -Quiet)
    Copy-Item $Smoke $exe -Force
  }
  'before there is a desktop' = {
    $shell = [Desktop]::Shell()
    Note "Explorer is process $shell, elevated $([Native]::IsElevated($shell)), integrity level $([Desktop]::Integrity($shell))"
    Stop-Desktop
    $env:RGB_STUDIO_WALLPAPER = $wallpaper
    [void](Start-App $exe '--minimized')
    $env:RGB_STUDIO_WALLPAPER = $null
    $script:app = Wait-For 30 { Get-MainApp $exe }
    Check 'the app runs as admin' ([Desktop]::Integrity($app.ProcessId) -eq 12288 -and [Native]::IsElevated($app.ProcessId)) "integrity level $([Desktop]::Integrity($app.ProcessId))"
    Check 'the app waits for the desktop' (Wait-For 60 { (Read-Log 'app.log') -match ' wallpaper 1: waiting for the desktop$' }) ((Read-Log 'app.log') -match 'wallpaper \d:')
    Check 'no player runs' (-not (Get-Player))
  }
  'a wallpaper' = {
    $shell = Start-Desktop
    Check 'Explorer runs as on an ordinary PC' ([Desktop]::Integrity($shell) -eq 8192 -and -not [Native]::IsElevated($shell)) "integrity level $([Desktop]::Integrity($shell))"
    $found = Wait-For 30 { Get-Player }
    Check 'the player runs' (@($found).Count -eq 1 -and $found.Path -eq $player) "$($found.Id) $($found.Path)"
    if (-not $found) { return }
    Check 'the player is not admin' ([Desktop]::Integrity($found.Id) -eq 8192 -and -not [Native]::IsElevated($found.Id)) "integrity level $([Desktop]::Integrity($found.Id)), elevated $([Native]::IsElevated($found.Id))"
    $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $window = Wait-For 30 { Get-WallpaperWindow $found.Id }
    Check 'its window is in the desktop''s' $window $(if ($window) { [Desktop]::Path($window) -join ' < ' } else { ([Desktop]::WindowsOf($found.Id) | ForEach-Object { [Desktop]::Path($_) -join ' < ' }) -join '; ' })
    if ($window) { Check 'it fills the screen' ("$([Native]::RectOf($window))" -eq "$($screen.X),$($screen.Y) $($screen.Width)x$($screen.Height)") "$([Native]::RectOf($window)), the screen has $($screen.Width)x$($screen.Height)" }
    # The runner's console, for one.
    Note "hidden, as they are in front of it: $([Desktop]::Clear() -join '; ')"
    $seen = Wait-For 60 { $part = Get-Share $pink; if ($part -gt 60) { $part } }
    if (-not $seen) { $seen = Get-Share $pink }
    Check 'it can be seen' ($seen -gt 60) "$seen% of the screen"
    Check 'what the player says is kept' ((Read-Log 'wallpaper-1.log') -match 'wallpaper running') ((Read-Log 'wallpaper-1.log') -join ' / ')
    $family = @(Get-Family $found.Id)
    Show-Memory 'player with a picture' $found.Id
    $high = @($family | Where-Object { [Desktop]::Integrity($_.ProcessId) -gt 8192 })
    Check 'nothing that it started is admin' ($high.Count -eq 0) "$($family.Count) processes: $(($family.Name | Sort-Object -Unique) -join ', ')"

    Check 'it is still the same one' (@(Get-Player).Count -eq 1 -and (Get-Player).Id -eq $found.Id) "process $((Get-Player).Id)"
    $said = @((Read-Log 'app.log') -match ' wallpaper 1: started')[-1]
    Check 'it has the rights that Explorer has here' ($said -match ', lowered: false$') $said
  }
  'the player is killed' = {
    $first = Get-Player
    $family = @(Get-Family $first.Id)
    Stop-Process -Id $first.Id -Force
    $next = Wait-For 30 { Get-Player | Where-Object { $_.Id -ne $first.Id } }
    $left = @(Wait-Gone $family)
    Check 'all that it had started is gone' ($family.Count -gt 1 -and $left.Count -eq 0) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
    Check 'the app has started it again' (@($next).Count -eq 1) "process $($first.Id), then $($next.Id)"
    Check 'and it plays, without admin rights' ((Wait-For 30 { Get-WallpaperWindow $next.Id }) -and [Desktop]::Integrity($next.Id) -eq 8192) "integrity level $([Desktop]::Integrity($next.Id))"
  }
  'the app is killed' = {
    $last = Get-Player
    # Its WebView2 has started its own programs by then.
    [void](Wait-For 30 { @(Get-Family $last.Id).Count -ge 6 })
    $family = @(Get-Family $last.Id)
    Stop-Process -Id $app.ProcessId -Force
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $gone = Wait-For 20 { -not (Get-Player) }
    Check 'the player is gone' $gone "after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s"
    $left = @(Wait-Gone $family)
    Check 'and so is all that it had started' ($family.Count -gt 1 -and $left.Count -eq 0) "of $($family.Count) processes: $(if ($left) { $left -join ', ' } else { 'none left' })"
  }
  'two wallpapers' = {
    # Both on the only screen: the one that was put there last covers the other.
    $env:RGB_STUDIO_WALLPAPER = "$wallpaper;$secondWallpaper"
    [void](Start-App $exe '--minimized')
    $env:RGB_STUDIO_WALLPAPER = $null
    $script:app = Wait-For 30 { Get-MainApp $exe }
    [void](Wait-For 60 { $all = @(Get-Player); $all.Count -eq 2 -and -not ($all | Where-Object { -not (Get-WallpaperWindow $_.Id) }) })
    # Their WebView2 has started its own programs by then.
    Start-Sleep 10
    $first, $second = Get-Player | Sort-Object StartTime
    Check 'two players run' ($first -and $second) "process $($first.Id), then $($second.Id)"
    if (-not $second) { return }
    foreach ($one in $first, $second) {
      $folders = @(Get-WebViews $one.Id | ForEach-Object { if ($_.CommandLine -match '--user-data-dir="?(.+?\\EBWebView)') { $Matches[1] } } | Sort-Object -Unique)
      $n = if ($one.Id -eq $first.Id) { 1 } else { 2 }
      Check "player $n has a WebView2 of its own" (@(Get-Browser $one.Id).Count -ge 3) "$(@(Get-WebViews $one.Id).Count) processes"
      Check 'in its own folder' ($folders.Count -eq 1 -and $folders[0] -like "$data\wallpaper-$n-webview\*") ($folders -join ', ')
    }
    $usual = Join-Path $env:LOCALAPPDATA 'frame-rust\webview-media\EBWebView'
    Check 'and not in the one that all players share' (-not (Test-Path $usual)) $usual

    $window = Get-WallpaperWindow $second.Id
    $browser = @(Get-Browser $second.Id)
    Stop-Process -Id $first.Id -Force
    $next = Wait-For 30 { Get-Player | Where-Object { $_.Id -notin $first.Id, $second.Id } }
    $over = Wait-For 30 { Get-WallpaperWindow $next.Id }
    Start-Sleep 5
    $left = @($browser | Where-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
    Check 'the first is killed: the second still runs' (Get-Process -Id $second.Id -ErrorAction SilentlyContinue) "process $($second.Id), the first is $($next.Id) now"
    Check 'with the WebView2 it had' ($browser.Count -gt 0 -and $left.Count -eq $browser.Count) "$($left.Count) of $($browser.Count) processes"
    Check 'and with its window' ($window -and (Get-WallpaperWindow $second.Id) -eq $window) $(if ($window) { [Desktop]::Path($window) -join ' < ' })
    # The first one has been put in front of it again.
    if ($over) { [Desktop]::Hide($over) }
    [void][Desktop]::Clear()
    $seen = Wait-For 20 { $part = Get-Share $green; if ($part -gt 60) { $part } }
    if (-not $seen) { $seen = Get-Share $green }
    Copy-Item (Join-Path $Out 'wallpaper.png') (Join-Path $Out 'second-wallpaper.png')
    Check 'it can still be seen' ($seen -gt 60) "$seen% of the screen"
    Stop-Process -Id $app.ProcessId -Force
    Check 'both end with the app' (Wait-For 20 { -not (Get-Player) })
  }
  'the log' = { Test-AppLog 0 'wallpaper \d: (waiting for the desktop|started, lowered: false|ended with Some\(-?1\))$|no tray icon' }
}

foreach ($picture in @($wallpaper, $pink), @($secondWallpaper, $green)) {
  $drawing = New-Object Drawing.Bitmap 640, 400
  [Drawing.Graphics]::FromImage($drawing).Clear($picture[1])
  $drawing.Save($picture[0])
  $drawing.Dispose()
}

foreach ($name in $parts.Keys) {
  Start-Case $name
  try { & $parts[$name] }
  catch {
    Check 'went through to the end' $false "$_ $($_.ScriptStackTrace)"
    try { Save-Screenshot (Join-Path $Out "failed-$($name -replace ' ', '-').png") } catch { }
  }
}
foreach ($name in 'app.log', 'wallpaper-1.log', 'wallpaper-2.log') {
  Write-Host "  ${name}:"
  Show-Log $name
}
Copy-Item (Join-Path $data '*.log') $Out
Stop-Everything
Complete-Tests $Out
