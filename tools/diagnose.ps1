# Collects everything needed to debug RGB Studio / OpenRGB into .\diagnostics
# (report.txt + copies of the logs). Read-only: changes nothing on the system.
# Usually run via "Collect Diagnostics.bat".

$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$out = Join-Path $root 'diagnostics'
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force -Path $out | Out-Null
$report = Join-Path $out 'report.txt'
# Folders of users are written without the user's name, with \ or / in them.
$ownName = '(?i)([a-z]:[\\/]+users[\\/]+)(?!public[\\/])[^\\/"`]+'
# The start of a network folder, \\server or \\?\UNC\server, and not of \\.\DISPLAY1.
# Some logs and all JSON files have each \ twice.
$network = '(?<![\\\w.?])(?:\\\\){1,2}(?:\?\\+UNC\\+)?(?![.?\\\s])'
# Here such a path ends at two spaces: what follows is the report's.
function W($s) {
    $s = "$s" -replace $ownName, '$1<user>' -replace "(?i)$network(?:(?!  )[^``""<>|:*?])*", '<network folder>'
    Add-Content -Path $report -Value $s -Encoding ASCII
}
# A line of a player's log without the names of what was played: a path becomes
# the number of the Workshop item, or only says what kind of file it is.
function Hide-Names($line) {
    $line = $line -replace 'title="(\\.|[^"\\])*"(, )?', '' -replace '(entry=`)[^`]*?(\.\w+)?`', '$1<file>$2`'
    [regex]::Replace($line, "(?i)(?:(?:\\\\+\?\\+)?(?<![a-z])[a-z]:[\\/]|$network)[^``""<>|:*?]*", {
        param($path)
        if ($path.Value -match '[\\/]431960[\\/]+(\d+)(?![^\\/])') { return "<Workshop $($Matches[1])>" }
        '<file>' + [regex]::Match($path.Value, '\.\w+(?=\s*$)').Value
    })
}
function Section($s) { W ''; W ('==== ' + $s + ' ====') }

W ('RGB Studio diagnostics  ' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
W ('Windows: ' + [Environment]::OSVersion.VersionString)

Section 'Processes'
Get-Process 'RGB Studio', 'OpenRGB', 'frame-tools', 'python*', 'py' -ErrorAction SilentlyContinue |
    ForEach-Object { W ('{0}  pid={1}  {2}' -f $_.ProcessName, $_.Id, $_.Path) }

Section 'OpenRGB SDK port 6742'
$l = Get-NetTCPConnection -LocalPort 6742 -State Listen -ErrorAction SilentlyContinue
if ($l) { W ('LISTENING (pid ' + ($l | Select-Object -First 1).OwningProcess + ')') } else { W 'NOT listening' }

Section 'Bundled OpenRGB versions'
foreach ($p in @('bin\OpenRGB\OpenRGB.exe', 'bin\OpenRGB.previous\OpenRGB.exe', 'bin\OpenRGB.1.1\OpenRGB.exe',
                 'dist\win-unpacked\resources\bin\OpenRGB\OpenRGB.exe')) {
    $f = Join-Path $root $p
    if (Test-Path $f) {
        $v = (Get-Item $f).VersionInfo
        W ('{0}: {1} / {2}  ({3})' -f $p, $v.FileVersion, $v.ProductVersion, (Get-Item $f).LastWriteTime)
    }
}

Section 'Scheduled task "RGB Studio" (prompt-free admin start)'
$t = Get-ScheduledTask -TaskName 'RGB Studio' -ErrorAction SilentlyContinue
if ($t) {
    W ('exe: ' + $t.Actions[0].Execute + ' ' + $t.Actions[0].Arguments)
    W ('logon trigger: ' + [bool](($t.Triggers | Measure-Object).Count) + '  instances: ' + $t.Settings.MultipleInstances + '  priority: ' + $t.Settings.Priority + '  state: ' + $t.State)
} else { W 'not registered' }

Section 'PawnIO driver'
$svc = Get-CimInstance Win32_SystemDriver -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'PawnIO*' }
if ($svc) {
    foreach ($s in $svc) {
        W ('{0}: state={1} start={2} path={3}' -f $s.Name, $s.State, $s.StartMode, $s.PathName)
        $drvPath = ($s.PathName -replace '^\\\?\?\\', '' -replace '^\\SystemRoot', $env:SystemRoot)
        if (Test-Path $drvPath) { W ('  version: ' + (Get-Item $drvPath).VersionInfo.FileVersion) }
    }
} else { W 'PawnIO NOT installed' }

Section 'Visual C++ runtime (Qt6 OpenRGB needs a recent one)'
foreach ($d in @('msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')) {
    $f = Join-Path $env:SystemRoot ('System32\' + $d)
    if (Test-Path $f) { W ($d + ': ' + (Get-Item $f).VersionInfo.FileVersion) } else { W ($d + ': MISSING') }
}

Section 'WebView2 (shows the window)'
$client = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
foreach ($k in @("HKLM:\SOFTWARE\WOW6432Node\$client", "HKCU:\Software\$client")) {
    $v = Get-ItemProperty $k -ErrorAction SilentlyContinue
    if ($v) { W ($k.Substring(0, 4) + ': ' + $v.pv) } else { W ($k.Substring(0, 4) + ': not there') }
}

Section 'Wallpapers'
# Whether a program has admin rights. Those that have can't be asked without them.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Rights {
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("advapi32.dll")] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
  [DllImport("advapi32.dll")] static extern bool GetTokenInformation(IntPtr token, int what, out int value, int size, out int needed);
  public static string Of(int pid) {
    IntPtr process = OpenProcess(0x1000, false, pid), token; // PROCESS_QUERY_LIMITED_INFORMATION
    if (process == IntPtr.Zero) return "rights unknown";
    try {
      if (!OpenProcessToken(process, 8, out token)) return "rights unknown"; // TOKEN_QUERY
      int elevated, needed;
      bool known = GetTokenInformation(token, 20, out elevated, 4, out needed); // TokenElevation
      CloseHandle(token);
      return !known ? "rights unknown" : elevated != 0 ? "WITH admin rights" : "without admin rights";
    } finally { CloseHandle(process); }
  }
}
'@
$running = @(Get-Process 'explorer', 'frame-tools', 'wallpaper32', 'wallpaper64' -ErrorAction SilentlyContinue)
foreach ($p in $running) { W ('running: {0}  pid={1}  {2}' -f $p.ProcessName, $p.Id, [Rights]::Of($p.Id)) }
if (-not ($running | Where-Object { $_.ProcessName -eq 'frame-tools' })) { W 'no player is running' }
$folders = @($root)
foreach ($k in @('HKLM:', 'HKCU:')) {
    $folders += Get-ItemProperty "$k\Software\Microsoft\Windows\CurrentVersion\Uninstall\*" -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -like 'RGB Studio*' } | ForEach-Object { (Split-Path -Parent $_.UninstallString.Trim('"')) + '\resources' }
}
# The player doesn't say its version, so it goes by the one that is downloaded.
$pin = Get-Content (Join-Path $PSScriptRoot 'update-wallpaper-player.ps1') -Raw
$wanted = [regex]::Match($pin, "(?m)^\`$version = '([^']+)'").Groups[1].Value
$program = [regex]::Match($pin, "(?m)^\`$program = '([^']+)'").Groups[1].Value
foreach ($folder in $folders) {
    $f = Join-Path $folder 'bin\frame-rust\frame-tools.exe'
    if (Test-Path -LiteralPath $f) {
        $have = (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash
        W ('player: ' + $f + '  ' + $(if ($have -eq $program) { "version $wanted" } else { "NOT version $wanted, SHA-256 $have" }))
    } else { W ('NO player: ' + $f) }
}
foreach ($card in Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue) {
    $shows = if ($card.CurrentHorizontalResolution) { 'shows {0}x{1}' -f $card.CurrentHorizontalResolution, $card.CurrentVerticalResolution } else { 'shows nothing' }
    W ('graphics card: {0}  driver {1} of {2:yyyy-MM-dd}, {3}' -f $card.Name, $card.DriverVersion, $card.DriverDate, $shows)
}
# Which card each monitor hangs on: a scene is to be drawn by that one.
try {
    Add-Type -ErrorAction Stop -TypeDefinition @'
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class Screens {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplayDevices(string device, uint n, ref Device found, uint how);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string device, int n, ref Mode mode);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Device {
    public int Size; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Card; public int State;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Id;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Key; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Mode {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
    public short Version, DriverVersion, Size, DriverExtra; public int Fields, X, Y, Orientation, FixedOutput;
    public short Color, Duplex, YResolution, TrueType, Collate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Form;
    public short LogPixels; public int Bits, Width, Height, Flags, Frequency, A, B, C, D, E, F, G, H; }
  public static string[] All() {
    var all = new List<string>();
    var screen = new Device(); screen.Size = Marshal.SizeOf(screen);
    for (uint i = 0; EnumDisplayDevices(null, i, ref screen, 0); i++) {
      if ((screen.State & 1) == 0) continue; // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP
      var mode = new Mode(); mode.Size = (short)Marshal.SizeOf(mode);
      string size = EnumDisplaySettings(screen.Name, -1, ref mode) ? mode.Width + "x" + mode.Height + " at " + mode.Frequency + " Hz" : "size unknown";
      all.Add(screen.Name + ": " + size + ", on " + screen.Card);
    }
    return all.ToArray();
  }
}
'@
    $screens = [Screens]::All()
    if (-not $screens) { throw 'Windows tells of none' }
    foreach ($screen in $screens) { W ('monitor ' + $screen) }
} catch { W ('monitors: unknown, ' + ($_.Exception.Message -replace '\s+', ' ')) }
# The player also reads what frame-rust's own app has set, scenes' quality too.
# It is run by who is signed in, which may be another account than this one.
$roaming = $env:APPDATA
$shell = Get-CimInstance Win32_Process -Filter "Name = 'explorer.exe'" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($shell) {
    $sid = (Invoke-CimMethod $shell GetOwnerSid -ErrorAction SilentlyContinue).Sid
    $its = if ($sid) { (Get-ItemProperty "Registry::HKEY_USERS\$sid\Volatile Environment" -ErrorAction SilentlyContinue).APPDATA }
    if ($its) { $roaming = $its }
}
W ('settings of frame-rust''s own app: ' + $(if (Test-Path -LiteralPath (Join-Path $roaming 'frame-rust\settings.json')) { 'THERE' } else { 'none' }))
# The last start on each monitor, and which log it has. A Workshop item is told by
# its number.
$ud = Join-Path $env:APPDATA 'rgb-studio'
$last = [ordered]@{}
$logOf = @{}
foreach ($line in Get-Content (Join-Path $ud 'app.log.old'), (Join-Path $ud 'app.log') -ErrorAction SilentlyContinue) {
    if ($line -match '^\S+ log of the wallpaper player on (\S+): (\S+)$') { $logOf[$Matches[1]] = $Matches[2] }
    elseif ($line -match '^(\S+) wallpaper player started on (\S+): (.+)$') { $last[$Matches[2]] = '{0}  at {1}' -f $Matches[3], $Matches[1] }
}
foreach ($monitor in $last.Keys) { W ('last started on {0}: {1}{2}' -f $monitor, $last[$monitor], $(if ($logOf[$monitor]) { ', see ' + $logOf[$monitor] })) }
# What a player has said of the card, of what it left out of a scene, and of trouble.
# Each monitor has a log. A monitor that is gone has an old one.
$telling = '^(DPI|Host Mode|GPU|Scene Stats|Model Stats|Target FPS) *: | render warning: |device lost|\] (vo=|video stopped|could not)|^Error: |^Worker panic at '
foreach ($log in Get-ChildItem $ud -Filter 'wallpaper-*.log' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending) {
    W ('{0}: last written at {1:yyyy-MM-ddTHH:mm:ss}Z' -f $log.BaseName, $log.LastWriteTimeUtc)
    $said = @(Get-Content -LiteralPath $log.FullName | Where-Object { $_ -match $telling } | Group-Object | Select-Object -First 30)
    foreach ($line in $said) { W ('{0}: {1}{2}' -f $log.BaseName, (Hide-Names $line.Name.Trim()), $(if ($line.Count -gt 1) { "  ($($line.Count) times)" })) }
}
$policy = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' -ErrorAction SilentlyContinue
W ('User Account Control: ' + $(if ($policy.EnableLUA -eq 0) { 'OFF (then Explorer has admin rights)' } else { 'on' }))
$s = Get-CimInstance Win32_Service -Filter "Name = 'seclogon'" -ErrorAction SilentlyContinue
if ($s) { W ('Secondary Logon (starts the player without admin rights): ' + $s.State + ', start ' + $s.StartMode) } else { W 'Secondary Logon: MISSING' }
$steam = (Get-ItemProperty 'HKCU:\Software\Valve\Steam' -ErrorAction SilentlyContinue).SteamPath
if ($steam) {
    $steam = $steam -replace '/', '\'
    $list = Join-Path $steam 'steamapps\libraryfolders.vdf'
    W ('Steam: ' + $steam + '  list of libraries: ' + $(if (Test-Path -LiteralPath $list) { 'there' } else { 'MISSING' }))
    $libraries = @($steam)
    if (Test-Path -LiteralPath $list) {
        $libraries += [regex]::Matches([IO.File]::ReadAllText($list), '"path"\s+"([^"]+)"') | ForEach-Object { $_.Groups[1].Value -replace '\\\\', '\' }
    }
    foreach ($library in ($libraries | Sort-Object -Unique)) {
        $items = Join-Path $library 'steamapps\workshop\content\431960'
        $count = if (Test-Path -LiteralPath $items) { @(Get-ChildItem -LiteralPath $items -Directory -ErrorAction SilentlyContinue).Count } else { 0 }
        $assets = Join-Path $library 'steamapps\common\wallpaper_engine\assets'
        W ('library: {0}  {1}, {2} wallpapers, {3}' -f $library, $(if (Test-Path -LiteralPath $library) { 'there' } else { 'NOT there' }), $count,
            $(if (Test-Path -LiteralPath $assets) { 'has Wallpaper Engine' } else { 'no Wallpaper Engine' }))
    }
} else { W 'Steam: not installed for this user' }

Section 'Installed copies'
foreach ($k in @('HKLM:', 'HKCU:')) {
    Get-ItemProperty "$k\Software\Microsoft\Windows\CurrentVersion\Uninstall\*" -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -like 'RGB Studio*' } |
        ForEach-Object { W ('{0} {1}  {2}' -f $k, $_.DisplayVersion, $_.UninstallString) }
}

Section 'Recent application errors mentioning OpenRGB / RGB Studio (last 6 h)'
try {
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Level = 2; StartTime = (Get-Date).AddHours(-6) } -ErrorAction Stop |
        Where-Object { $_.Message -match 'OpenRGB|RGB Studio' } | Select-Object -First 10 |
        ForEach-Object { W ('[' + $_.TimeCreated + '] ' + ($_.Message -replace '\s+', ' ')) }
} catch { W '(none)' }

Section 'USB devices (VID:PID)'
$ids = Get-CimInstance Win32_PnPEntity -ErrorAction SilentlyContinue | ForEach-Object { $_.DeviceID } |
    Select-String -Pattern 'VID_([0-9A-F]{4})&PID_([0-9A-F]{4})' -AllMatches |
    ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value + ':' + $_.Groups[2].Value } | Sort-Object -Unique
W ($ids -join '  ')

# ---- copy logs / configs ----
foreach ($f in @('app.log', 'app.log.old', 'install.log', 'settings.json', 'state.json', 'zones.json', 'zonefmt.json')) {
    $src = Join-Path $ud $f
    if (-not (Test-Path $src)) { continue }
    if ($f -notmatch '^(app|settings)\.') { Copy-Item $src (Join-Path $out $f); continue }
    # Without the paths of the user's own files. Other lines of app.log than those
    # of wallpapers only have the app's.
    $text = @(Get-Content -LiteralPath $src -Encoding UTF8 | ForEach-Object {
        $(if ($f -eq 'settings.json' -or $_ -match 'wallpaper') { Hide-Names $_ } else { $_ }) -replace $ownName, '$1<user>'
    })
    [IO.File]::WriteAllLines((Join-Path $out $f), [string[]]$text)
}
$cfg = Join-Path $ud 'openrgb-config'
if (Test-Path $cfg) {
    if (Test-Path (Join-Path $cfg 'OpenRGB.json')) { Copy-Item (Join-Path $cfg 'OpenRGB.json') (Join-Path $out 'OpenRGB.json') }
    $logs = Get-ChildItem $cfg -Recurse -Filter '*.log' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 3
    $i = 0
    foreach ($lg in $logs) { $i++; Copy-Item $lg.FullName (Join-Path $out ('openrgb_' + $i + '_' + $lg.Name)) }
    Section 'OpenRGB config dir'
    Get-ChildItem $cfg -Recurse -ErrorAction SilentlyContinue | Select-Object -First 40 |
        ForEach-Object { W ($_.FullName.Substring($cfg.Length) + '  ' + $_.LastWriteTime) }
}
# What the last player of each monitor has said, without the wallpaper's name.
Get-ChildItem $ud -Filter 'wallpaper-*.log' -ErrorAction SilentlyContinue | ForEach-Object {
    Get-Content -LiteralPath $_.FullName -Tail 100 | ForEach-Object { Hide-Names $_ } | Set-Content (Join-Path $out ($_.Name + '.tail.txt')) -Encoding ASCII
}
foreach ($f in @('kraken\driver.log', 'kraken\monsgeek.log')) {
    $src = Join-Path $root $f
    if (Test-Path $src) {
        Get-Content $src -Tail 200 | Set-Content (Join-Path $out ((Split-Path $f -Leaf) + '.tail.txt')) -Encoding ASCII
    }
}

Write-Host "Diagnostics saved to: $out" -ForegroundColor Green
