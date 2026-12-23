# What the other tools\smoke-*.ps1 share. For Windows PowerShell 5.1.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# These tests install and uninstall RGB Studio, change its scheduled task and
# delete its data.
if ($env:CI -ne 'true') { throw 'Only for a throwaway machine. This one is not (CI is not "true").' }

$root = Split-Path -Parent $PSScriptRoot
$version = [regex]::Match([IO.File]::ReadAllText((Join-Path $root 'Cargo.toml')), '(?m)^version = "([^"]+)"').Groups[1].Value
$data = Join-Path $env:APPDATA 'rgb-studio'
$ownFolder = Join-Path $env:LOCALAPPDATA 'Programs\RGB Studio'
$oldGuid = '30087bc8-604d-562e-a473-3c6edd703c4b'
$uninstall = 'Software\Microsoft\Windows\CurrentVersion\Uninstall'
$global:results = New-Object Collections.ArrayList
$global:case = ''

Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type -IgnoreWarnings -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Native {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom;
    public override string ToString() { return Left + "," + Top + " " + (Right - Left) + "x" + (Bottom - Top); } }
  [StructLayout(LayoutKind.Sequential)] struct Label { public IntPtr Sid; public uint Attributes; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct StartupInfo {
    public int cb; public string reserved, desktop, title; public int x, y, w, h, cw, ch, fill, flags;
    public short show, reserved2; public IntPtr reserved3, stdin, stdout, stderr; }
  [StructLayout(LayoutKind.Sequential)] struct ProcessInfo { public IntPtr process, thread; public int pid, tid; }
  delegate bool OnWindow(IntPtr window, IntPtr more);

  [DllImport("user32.dll")] static extern bool EnumWindows(OnWindow each, IntPtr more);
  [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr window, out int pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int max);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr window, int x, int y, int w, int h, bool paint);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint what, int x, int y, uint data, IntPtr extra);
  [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int what, out int value, int size, out int needed);
  [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool CreateRestrictedToken(IntPtr token, uint flags, int a, IntPtr b, int c, IntPtr d, int e, IntPtr f, out IntPtr made);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int what, ref Label value, int size);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int what, ref IntPtr value, int size);
  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool ConvertStringSidToSid(string text, out IntPtr sid);
  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool ConvertStringSecurityDescriptorToSecurityDescriptor(string text, int revision, out IntPtr made, IntPtr size);
  [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetSecurityDescriptorDacl(IntPtr descriptor, out bool present, out IntPtr list, out bool byDefault);
  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CreateProcessAsUser(IntPtr token, string exe, StringBuilder line, IntPtr a, IntPtr b, bool inherit, uint flags, IntPtr env, string folder, ref StartupInfo start, out ProcessInfo made);

  static Native() { SetProcessDPIAware(); }

  public static bool IsElevated(int pid) {
    IntPtr process = OpenProcess(0x1000, false, pid), token; // PROCESS_QUERY_LIMITED_INFORMATION
    if (process == IntPtr.Zero) throw new Win32Exception();
    if (!OpenProcessToken(process, 8, out token)) throw new Win32Exception(); // TOKEN_QUERY
    int elevated, needed;
    try {
      if (!GetTokenInformation(token, 20, out elevated, 4, out needed)) throw new Win32Exception(); // TokenElevation
      return elevated != 0;
    } finally { CloseHandle(token); CloseHandle(process); }
  }

  static void Must(bool done) { if (!done) throw new Win32Exception(); }
  // Starts a program with what is left of an administrator's rights after a
  // double click. The runners' own user always has all of them, so Windows
  // doesn't make such a token by itself there.
  public static int StartWithoutAdmin(string line, string folder, string user) {
    IntPtr mine, less, owner, descriptor, list; bool present, byDefault; ProcessInfo made;
    var medium = new Label { Attributes = 0x20 }; // SE_GROUP_INTEGRITY
    Must(OpenProcessToken(GetCurrentProcess(), 0xF01FF, out mine)); // TOKEN_ALL_ACCESS
    Must(CreateRestrictedToken(mine, 4, 0, IntPtr.Zero, 0, IntPtr.Zero, 0, IntPtr.Zero, out less)); // LUA_TOKEN
    Must(ConvertStringSidToSid("S-1-16-8192", out medium.Sid));
    Must(SetTokenInformation(less, 25, ref medium, Marshal.SizeOf(medium) + 12)); // TokenIntegrityLevel
    // What it makes belongs to the user, not to the administrators, or it
    // couldn't use its own things.
    Must(ConvertStringSidToSid(user, out owner));
    Must(SetTokenInformation(less, 4, ref owner, IntPtr.Size)); // TokenOwner
    Must(ConvertStringSecurityDescriptorToSecurityDescriptor("D:(A;;GA;;;SY)(A;;GA;;;" + user + ")", 1, out descriptor, IntPtr.Zero));
    Must(GetSecurityDescriptorDacl(descriptor, out present, out list, out byDefault));
    Must(SetTokenInformation(less, 6, ref list, IntPtr.Size)); // TokenDefaultDacl
    var start = new StartupInfo(); start.cb = Marshal.SizeOf(start);
    Must(CreateProcessAsUser(less, null, new StringBuilder(line), IntPtr.Zero, IntPtr.Zero, false, 0x08000000, IntPtr.Zero, folder, ref start, out made)); // CREATE_NO_WINDOW
    CloseHandle(made.thread); CloseHandle(made.process);
    return made.pid;
  }

  // A process has more windows than the one people see.
  public static IntPtr WindowOf(int pid, string title) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((window, more) => {
      int owner; GetWindowThreadProcessId(window, out owner);
      if (owner != pid) return true;
      var text = new StringBuilder(200); GetWindowText(window, text, 200);
      Rect rect; GetWindowRect(window, out rect);
      if (text.ToString() != title || rect.Right - rect.Left < 200) return true;
      found = window; return false;
    }, IntPtr.Zero);
    return found;
  }
  public static Rect RectOf(IntPtr window) { Rect rect; GetWindowRect(window, out rect); return rect; }

  public static void Click(int x, int y) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(150);
    mouse_event(2, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(60);
    mouse_event(4, 0, 0, 0, IntPtr.Zero);
    System.Threading.Thread.Sleep(100); SetCursorPos(5, 300);
  }
  public static void Drag(int x, int y, int toX, int toY) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(150);
    mouse_event(2, 0, 0, 0, IntPtr.Zero);
    for (int i = 1; i <= 10; i++) {
      System.Threading.Thread.Sleep(50);
      SetCursorPos(x + (toX - x) * i / 10, y + (toY - y) * i / 10);
    }
    System.Threading.Thread.Sleep(150); mouse_event(4, 0, 0, 0, IntPtr.Zero);
  }
}
'@

# ---- What was checked ----
function Start-Case($name) {
  $global:case = $name
  Write-Host ''
  Write-Host "==== $name ===="
}
function Note($text) { Write-Host "  note:   $text" }
function Check($what, $ok, $found = '') {
  $ok = [bool]$ok
  $found = ("$found" -replace '\s+', ' ').Trim()
  if ($found.Length -gt 400) { $found = $found.Substring(0, 400) + '...' }
  Write-Host ('  {0} {1}{2}' -f $(if ($ok) { 'ok:    ' } else { 'FAILED:' }), $what, $(if ($found) { " -> $found" }))
  [void]$global:results.Add([pscustomobject]@{ case = $global:case; ok = $ok; check = $what; found = $found })
}
# Ends the script, with 1 if something failed or nothing was looked at.
function Complete-Tests($out) {
  $global:results | ConvertTo-Json -Depth 3 | Set-Content (Join-Path $out 'results.json') -Encoding UTF8
  $bad = @($global:results | Where-Object { -not $_.ok })
  Write-Host ''
  Write-Host "$($global:results.Count) checks, $($bad.Count) failed"
  foreach ($one in $bad) { Write-Host "  FAILED: $($one.case): $($one.check) -> $($one.found)" }
  exit [int]($bad.Count -gt 0 -or $global:results.Count -eq 0)
}
# Waits until the block gives something, and returns that (or nothing).
function Wait-For([int]$seconds, [scriptblock]$what) {
  $end = (Get-Date).AddSeconds($seconds)
  while ($true) {
    $got = & $what
    if ($got) { return $got }
    if ((Get-Date) -gt $end) { return $null }
    Start-Sleep -Milliseconds 200
  }
}

# ---- Processes ----
# Runs a setup and returns its exit code. Not Start-Process -Wait: that would
# also wait for the app which the setup starts.
function Invoke-Setup($file, $arguments, [int]$minutes = 5) {
  $start = New-Object Diagnostics.ProcessStartInfo $file, $arguments
  $start.UseShellExecute = $true # so that nothing inherits this script's output
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $process = [Diagnostics.Process]::Start($start)
  if (-not $process.WaitForExit($minutes * 60000)) { $process.Kill(); throw "$file didn't end within $minutes minutes" }
  $global:setupSeconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
  $process.ExitCode
}
function Start-App($exe, $arguments = '') {
  $start = New-Object Diagnostics.ProcessStartInfo $exe, $arguments
  $start.UseShellExecute = $true
  [Diagnostics.Process]::Start($start)
}
function Start-WithoutAdmin($line) {
  $user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  [Native]::StartWithoutAdmin($line, "$env:SystemRoot\System32", $user)
}
function Get-App { @(Get-Process 'RGB Studio' -ErrorAction SilentlyContinue) }
# The app's own process, not its helpers: v1.1.1's have the same name.
function Get-MainApp($exe) {
  Get-CimInstance Win32_Process -Filter "Name = 'RGB Studio.exe'" |
    Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -notmatch '--type=' } | Select-Object -First 1
}
# Everything a process has started, and what that has started.
function Get-Family([int]$id) {
  $all = Get-CimInstance Win32_Process
  $family = @($all | Where-Object { $_.ProcessId -eq $id })
  for ($i = 0; $i -lt $family.Count; $i++) {
    $parent = $family[$i]
    $family += @($all | Where-Object { $_.ParentProcessId -eq $parent.ProcessId -and $_.ProcessId -ne $parent.ProcessId -and $_.CreationDate -ge $parent.CreationDate })
  }
  $family
}
function Get-WebViews([int]$id) { @(Get-Family $id | Where-Object { $_.Name -eq 'msedgewebview2.exe' }) }
# In MB: what only these processes use, and what they have in memory.
function Get-Memory($family) {
  $private = 0; $working = 0; $count = 0
  foreach ($one in $family) {
    $process = Get-Process -Id $one.ProcessId -ErrorAction SilentlyContinue
    if ($process) { $private += $process.PrivateMemorySize64; $working += $process.WorkingSet64; $count++ }
  }
  [pscustomobject]@{ Count = $count; Private = [math]::Round($private / 1MB, 1); Working = [math]::Round($working / 1MB, 1) }
}
function Show-Memory($when, [int]$id) {
  foreach ($group in Get-Family $id | Group-Object Name) {
    $memory = Get-Memory $group.Group
    Write-Host ('  memory: {0}: {1} x{2}: {3} MB private, {4} MB working set' -f $when, $group.Name, $memory.Count, $memory.Private, $memory.Working)
  }
}
function Stop-Everything {
  foreach ($name in 'RGB Studio', 'OpenRGB') { Get-Process $name -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue }
  Get-CimInstance Win32_Process -Filter "Name = 'powershell.exe'" | Where-Object { $_.CommandLine -like '*\resources\bin\sensors.ps1*' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  [void](Wait-For 15 { -not (Get-App) })
}

# ---- Files ----
function Read-Json($name) {
  $file = Join-Path $data $name
  if (Test-Path $file) { [IO.File]::ReadAllText($file) | ConvertFrom-Json }
}
function Write-Text($file, $text) {
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $file) | Out-Null
  [IO.File]::WriteAllText($file, $text, (New-Object Text.UTF8Encoding $false))
}
function Read-Log($name) {
  $file = Join-Path $data $name
  if (-not (Test-Path $file)) { return @() }
  # The app and the installer may be writing to it.
  $stream = New-Object IO.FileStream $file, 'Open', 'Read', 'ReadWrite, Delete'
  $reader = New-Object IO.StreamReader $stream, $true
  try { @($reader.ReadToEnd() -split "`r?`n" | Where-Object { $_ }) } finally { $reader.Close() }
}
function Show-Log($name, [int]$skip = 0) {
  Read-Log $name | Select-Object -Skip $skip | ForEach-Object { Write-Host "    | $_" }
}

# ---- What Windows knows about the installation ----
function Get-Entries {
  foreach ($hive in 'HKLM', 'HKCU') {
    foreach ($key in $uninstall, $uninstall.Replace('Software\', 'Software\WOW6432Node\')) {
      Get-ItemProperty "${hive}:\$key\*" -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -like 'RGB Studio*' } |
        ForEach-Object { [pscustomobject]@{ Hive = $hive; Version = $_.DisplayVersion; Uninstall = $_.UninstallString } }
    }
  }
}
$linkFolders = @{
  'Start menu' = @([Environment]::GetFolderPath('StartMenu'), [Environment]::GetFolderPath('CommonStartMenu'))
  'desktop'    = @([Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('CommonDesktopDirectory'))
}
function Get-Links($place) {
  $shell = New-Object -ComObject WScript.Shell
  $explorer = New-Object -ComObject Shell.Application
  Get-ChildItem $linkFolders[$place] -Recurse -Filter '*RGB Studio*.lnk' -ErrorAction SilentlyContinue | ForEach-Object {
    $item = $explorer.Namespace($_.DirectoryName).ParseName($_.Name)
    [pscustomobject]@{ Path = $_.FullName; Target = $shell.CreateShortcut($_.FullName).TargetPath; AppId = $item.ExtendedProperty('System.AppUserModel.ID') }
  }
}
function Get-Task { Get-ScheduledTask -TaskName 'RGB Studio' -ErrorAction SilentlyContinue }

# ---- The window ----
function Get-Window([int]$id) {
  $window = [Native]::WindowOf($id, 'RGB Studio')
  if ($window -ne [IntPtr]::Zero) { $window }
}
function Get-VisibleWindow([int]$id) {
  $window = Get-Window $id
  if ($window -and [Native]::IsWindowVisible($window)) { $window }
}
function Save-Screenshot($file) {
  $area = [Windows.Forms.SystemInformation]::VirtualScreen
  $picture = New-Object Drawing.Bitmap $area.Width, $area.Height
  $canvas = [Drawing.Graphics]::FromImage($picture)
  try { $canvas.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size); $picture.Save($file) }
  finally { $canvas.Dispose(); $picture.Dispose() }
}
# How many different colors a window shows, and how much of it is in the most
# common one. An empty page has one color.
function Get-Colors($window) {
  $rect = [Native]::RectOf($window)
  $screen = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
  $left = [math]::Max($rect.Left, 0); $top = [math]::Max($rect.Top, 0)
  Get-AreaColors $left $top ([math]::Min($rect.Right, $screen.Right) - $left) ([math]::Min($rect.Bottom, $screen.Bottom) - $top)
}
# The same for a part of the screen.
function Get-AreaColors([int]$left, [int]$top, [int]$width, [int]$height) {
  $picture = New-Object Drawing.Bitmap $width, $height
  $canvas = [Drawing.Graphics]::FromImage($picture)
  $canvas.CopyFromScreen($left, $top, 0, 0, $picture.Size)
  $canvas.Dispose()
  $seen = @{}
  for ($y = 0; $y -lt $height; $y += 5) { for ($x = 0; $x -lt $width; $x += 5) { $seen[$picture.GetPixel($x, $y).ToArgb()]++ } }
  $picture.Dispose()
  $most = ($seen.Values | Measure-Object -Maximum -Sum)
  [pscustomobject]@{ Count = $seen.Count; Most = [math]::Round(100 * $most.Maximum / $most.Sum) }
}
# The window is there before its page has drawn anything, most of all with a
# WebView2 that runs for the first time. So this says how long that took.
# An empty window has about 180 colors with its edges, a drawn page over 800.
function Test-Colors($what, $window) {
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $first = Get-Colors $window
  $drawn = Wait-For 60 { $now = Get-Colors $window; if ($now.Count -gt 400 -and $now.Most -lt 80) { $now } }
  $last = if ($drawn) { $drawn } else { Get-Colors $window }
  $found = "$($last.Count) colors, $($last.Most)% in one"
  if ($watch.Elapsed.TotalSeconds -gt 3) { $found += ", after $([math]::Round($watch.Elapsed.TotalSeconds, 1)) s; at first $($first.Count) colors, $($first.Most)% in one" }
  if (-not $drawn) { $found += "; texts: $((Get-Texts $window) -join ' | ')" }
  Check "${what}: the window isn't blank" $drawn $found
}
# The texts of the page, as a screen reader gets them.
function Get-Texts($window) {
  $all = [Windows.Automation.AutomationElement]::FromHandle($window).FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition)
  @($all | ForEach-Object { $_.Current.Name } | Where-Object { $_ } | Select-Object -Unique)
}
# A click with the real mouse on one of the page's own three window buttons,
# which are 46 wide and 36 high.
function Push-TitleButton($window, $name) {
  $fromRight = @{ minimize = 3; maximize = 2; close = 1 }[$name]
  $rect = [Native]::RectOf($window)
  # A maximized window reaches a little over the edges of the screen.
  $right = [math]::Min($rect.Right, [Windows.Forms.Screen]::PrimaryScreen.WorkingArea.Right)
  $top = [math]::Max($rect.Top, 0)
  [Native]::Click($right - 46 * $fromRight + 23, $top + 18)
}

# ---- The page, through the debugging port of the browser behind it ----
function Open-Page([int]$port, $address, [int]$seconds = 60) {
  $target = Wait-For $seconds {
    try { Invoke-RestMethod "http://127.0.0.1:$port/json/list" -TimeoutSec 5 | ForEach-Object { $_ } | Where-Object { $_.type -eq 'page' -and $_.url -like $address } | Select-Object -First 1 } catch { }
  }
  if (-not $target) { return }
  $socket = New-Object Net.WebSockets.ClientWebSocket
  $socket.ConnectAsync($target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
  $page = @{ Socket = $socket; Url = $target.url; Next = 1; Messages = (New-Object Collections.ArrayList) }
  # Both also bring what was said before.
  [void](Send-Page $page 'Runtime.enable')
  [void](Send-Page $page 'Log.enable')
  $page
}
function Close-Page($page) { if ($page) { $page.Socket.Dispose() } }
function Send-Page($page, $method, $params = @{}) {
  $id = $page.Next++
  $bytes = [Text.Encoding]::UTF8.GetBytes((@{ id = $id; method = $method; params = $params } | ConvertTo-Json -Depth 9 -Compress))
  $limit = New-Object Threading.CancellationTokenSource 90000
  $page.Socket.SendAsync((New-Object ArraySegment[byte] (, $bytes)), 'Text', $true, $limit.Token).Wait()
  $buffer = New-Object byte[] 65536
  while ($true) {
    $message = New-Object IO.MemoryStream
    do {
      $part = $page.Socket.ReceiveAsync((New-Object ArraySegment[byte] (, $buffer)), $limit.Token).Result
      $message.Write($buffer, 0, $part.Count)
    } until ($part.EndOfMessage)
    $answer = [Text.Encoding]::UTF8.GetString($message.ToArray()) | ConvertFrom-Json
    if ($answer.id -eq $id) {
      if ($answer.error) { throw "${method}: $($answer.error.message)" }
      return $answer.result
    }
    switch ($answer.method) {
      'Runtime.exceptionThrown' { [void]$page.Messages.Add("exception: $($answer.params.exceptionDetails.text) $($answer.params.exceptionDetails.exception.description)") }
      'Log.entryAdded' { [void]$page.Messages.Add("$($answer.params.entry.level): $($answer.params.entry.text) $($answer.params.entry.url)") }
      'Runtime.consoleAPICalled' { [void]$page.Messages.Add("console.$($answer.params.type): $(($answer.params.args | ForEach-Object { "$($_.value)$($_.description)" }) -join ' ')") }
    }
  }
}
# Runs JavaScript in the page. Its result as JSON text; a failure as "threw: ...".
function Invoke-Page($page, $script) {
  $wrapped = "(async () => { try { return JSON.stringify(await (async () => ($script))()) } catch (e) { return 'threw: ' + ((e && e.message) || e) } })()"
  $done = Send-Page $page 'Runtime.evaluate' @{ expression = $wrapped; awaitPromise = $true; returnByValue = $true }
  $done.result.value
}
function Push-InPage($page, $selector) {
  $at = Invoke-Page $page "(() => { const r = document.querySelector('$selector').getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()" | ConvertFrom-Json
  foreach ($type in 'mousePressed', 'mouseReleased') {
    [void](Send-Page $page 'Input.dispatchMouseEvent' @{ type = $type; x = $at.x; y = $at.y; button = 'left'; clickCount = 1 })
  }
}

# ---- What both tests check ----
# Lines a PC without any devices may have in app.log. Anything else is reported.
$expectedLines = @(
  'starting OpenRGB: .*\\resources\\bin\\OpenRGB\\OpenRGB\.exe$'
  'firewall: OpenRGB SDK kept local \(ok\)$'
  'OpenRGB server up after \d+ s$'
  'SDK protocol in use: \d+$'
  'connected: 0 devices: $'
  'logon task: (unchanged|registered \((start with Windows|no auto-start)\))$'
) -join '|'
function Test-AppLog([int]$skip, $more = $null) {
  $lines = @(Read-Log 'app.log' | Select-Object -Skip $skip)
  Check 'app.log: no panic' (-not ($lines -match 'panic')) ($lines -match 'panic' -join ' / ')
  $expected = @($expectedLines, $more | Where-Object { $_ }) -join '|'
  $odd = @($lines | Where-Object { $_ -notmatch "^\S+ ($expected)" })
  Check 'app.log: nothing unexpected' ($lines.Count -gt 0 -and $odd.Count -eq 0) $(if ($odd) { $odd -join ' / ' } else { "$($lines.Count) lines" })
}
function Test-Task($exe, [bool]$atLogon) {
  $task = Get-Task
  Check 'scheduled task: starts the new exe' ($task -and $task.Actions[0].Execute -eq $exe) $task.Actions[0].Execute
  if (-not $task) { return }
  Check 'scheduled task: in the tray, as admin, without a password' `
    ($task.Actions[0].Arguments -eq '--minimized' -and "$($task.Principal.RunLevel)" -eq 'Highest' -and "$($task.Principal.LogonType)" -eq 'Interactive') `
    "$($task.Actions[0].Arguments), $($task.Principal.RunLevel), $($task.Principal.LogonType), user $($task.Principal.UserId)"
  Check 'scheduled task: instances, priority, no time limit' `
    ("$($task.Settings.MultipleInstances)" -eq 'Parallel' -and $task.Settings.Priority -eq 4 -and $task.Settings.ExecutionTimeLimit -eq 'PT0S') `
    "$($task.Settings.MultipleInstances), $($task.Settings.Priority), $($task.Settings.ExecutionTimeLimit)"
  $triggers = @($task.Triggers | Where-Object { $_ })
  Check "scheduled task: starts with Windows = $atLogon" (($triggers.Count -gt 0) -eq $atLogon) "$($triggers.Count) trigger(s) $($triggers | ForEach-Object { $_.CimClass.CimClassName })"
}
# Uninstalls the new version and checks what is left.
function Test-Uninstall($folder) {
  $code = Invoke-Setup (Join-Path $folder 'uninstall.exe') '/S'
  # It goes on in a copy of itself, so the first process ends early.
  $gone = Wait-For 60 { -not (Test-Path (Join-Path $folder 'uninstall.exe')) -and -not (Get-Task) -and -not (Get-Entries) }
  Check 'uninstall: ended' $gone "exit code $code"
  # Asked for a folder that isn't there, Get-ChildItem looks through all beside it.
  $left = @(if (Test-Path -LiteralPath $folder) { Get-ChildItem -LiteralPath $folder -Recurse -File })
  Check 'uninstall: the program is gone' ($left.Count -eq 0) $(if ($left) { "$($left.Count) files left: $($left[0].FullName)" } else { 'no file left' })
  Check 'uninstall: the entry is gone' (-not (Get-Entries)) (Get-Entries | Out-String)
  $links = @('Start menu', 'desktop' | ForEach-Object { Get-Links $_ })
  Check 'uninstall: the shortcuts are gone' ($links.Count -eq 0) $links.Path
  Check 'uninstall: the scheduled task is gone' (-not (Get-Task)) (Get-Task).TaskName
  Check 'uninstall: the app is closed' (-not (Get-App)) (Get-App | ForEach-Object Path)
  Check 'uninstall: the user''s data stays' ((Test-Path (Join-Path $data 'settings.json')) -and (Test-Path (Join-Path $data 'profiles.json'))) ((Get-ChildItem $data -Name) -join ', ')
}
