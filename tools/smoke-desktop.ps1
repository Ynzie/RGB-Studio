# What tools\smoke-wallpaper.ps1 and tools\smoke-upgrade.ps1 need for a wallpaper
# that really plays: a desktop as an ordinary PC has it, a video, and a look at
# the screen. Read after smoke-common.ps1. For Windows PowerShell 5.1.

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
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string device, int n, ref Mode mode);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettings(ref Mode mode, uint how);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplayDevices(string device, uint n, ref Device found, uint how);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern int GetSystemMetrics(int what);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Mode {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
    public short Version, DriverVersion, Size, DriverExtra; public int Fields, X, Y, Orientation, FixedOutput;
    public short Color, Duplex, YResolution, TrueType, Collate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Form;
    public short LogPixels; public int Bits, Width, Height, Flags, Frequency, A, B, C, D, E, F, G, H; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Device {
    public int Size; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Text; public int State;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Id;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Key; }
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

  [DllImport("ntdll.dll")] static extern int NtSuspendProcess(IntPtr process);
  // From then on it does nothing at all. It can still be ended.
  public static void Suspend(int pid) {
    IntPtr process = OpenProcess(0x800, false, pid); // PROCESS_SUSPEND_RESUME
    try { Must(process != IntPtr.Zero); if (NtSuspendProcess(process) != 0) throw new Exception("process " + pid + " couldn't be suspended"); }
    finally { CloseHandle(process); }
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
  public static void Unhide(IntPtr window) { ShowWindowAsync(window, 8); } // SW_SHOWNA

  // Such as "1024x768".
  public static string Screen() { return GetSystemMetrics(0) + "x" + GetSystemMetrics(1); }
  static Mode Empty() { var mode = new Mode(); mode.Size = (short)Marshal.SizeOf(mode); return mode; }
  // What the screen can be set to, in the colors it has now.
  public static string[] Screens() {
    var all = new List<string>(); var mode = Empty(); var now = Empty();
    EnumDisplaySettings(null, -1, ref now);
    for (int i = 0; EnumDisplaySettings(null, i, ref mode); i++) {
      string name = mode.Width + "x" + mode.Height;
      if (mode.Bits == now.Bits && !all.Contains(name)) all.Add(name);
    }
    return all.ToArray();
  }
  // 0 if Windows has done it.
  public static int SetScreen(string size) {
    var mode = Empty(); EnumDisplaySettings(null, -1, ref mode);
    mode.Width = int.Parse(size.Split('x')[0]); mode.Height = int.Parse(size.Split('x')[1]);
    mode.Fields = 0x180000; // DM_PELSWIDTH, DM_PELSHEIGHT
    return ChangeDisplaySettings(ref mode, 0);
  }
  // As Windows tells all programs when a monitor comes or goes.
  public static void TellOfMonitors() { PostMessage((IntPtr)0xFFFF, 0x7E, (IntPtr)32, IntPtr.Zero); } // WM_DISPLAYCHANGE

  // The window to which the taskbar tells what happens to the app's icon, and the
  // message: as the crate tray-icon has them. The icon's number there is one of
  // the first few.
  public static IntPtr TrayWindow(int pid) {
    foreach (IntPtr window in WindowsOf(pid)) if (Name(window) == "tray_icon_app") return window;
    return IntPtr.Zero;
  }
  // As a click on the icon with the right button. The app opens no menu as long as
  // the taskbar can't say where the icon is.
  public static bool OpenTrayMenu(IntPtr window) { return PostMessage(window, 6002, IntPtr.Zero, (IntPtr)0x205); } // WM_RBUTTONUP
  public static void CloseTrayMenu(IntPtr window) { PostMessage(window, 0x1F, IntPtr.Zero, IntPtr.Zero); } // WM_CANCELMODE
  [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l, uint how, uint wait, out IntPtr answer);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr menu);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuString(IntPtr menu, uint item, StringBuilder text, int max, uint how);
  [DllImport("user32.dll")] static extern bool GetMenuItemRect(IntPtr window, IntPtr menu, uint item, out Box box);
  // The menu that an open menu's window shows, or 0.
  static IntPtr MenuOf(IntPtr window) {
    IntPtr menu;
    return SendMessageTimeout(window, 0x1E1, IntPtr.Zero, IntPtr.Zero, 2, 2000, out menu) == IntPtr.Zero ? IntPtr.Zero : menu; // MN_GETHMENU, SMTO_ABORTIFHUNG
  }
  static string MenuText(IntPtr menu, int item) { var text = new StringBuilder(200); GetMenuString(menu, (uint)item, text, 200, 0x400); return text.ToString(); } // MF_BYPOSITION
  // Its items, without the lines between them.
  public static string[] MenuTexts(IntPtr window) {
    var all = new List<string>(); IntPtr menu = MenuOf(window);
    for (int i = 0; i < GetMenuItemCount(menu); i++) if (MenuText(menu, i) != "") all.Add(MenuText(menu, i));
    return all.ToArray();
  }
  // The middle of an item on the screen, or null.
  public static int[] MenuPlace(IntPtr window, string text) {
    IntPtr menu = MenuOf(window);
    for (int i = 0; i < GetMenuItemCount(menu); i++) {
      Box box;
      if (MenuText(menu, i) == text && GetMenuItemRect(window, menu, (uint)i, out box)) return new int[] { (box.Left + box.Right) / 2, (box.Top + box.Bottom) / 2 };
    }
    return null;
  }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Icon {
    public int Size; public IntPtr Window; public int Id, Fields, Message; public IntPtr Picture;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Tip; public int State, StateMask;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Info; public int Version;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string Title; public int Flags; public Guid Guid; public IntPtr Balloon; }
  [StructLayout(LayoutKind.Sequential)] struct IconName { public int Size; public IntPtr Window; public int Id; public Guid Guid; }
  [StructLayout(LayoutKind.Sequential)] struct Box { public int Left, Top, Right, Bottom; }
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern bool Shell_NotifyIcon(int what, ref Icon icon);
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref IconName icon, out Box box);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Box box);
  // Whether the taskbar has the icon: it is asked to change nothing of it.
  public static bool HasIcon(IntPtr window) {
    var icon = new Icon(); icon.Size = Marshal.SizeOf(icon); icon.Window = window;
    for (icon.Id = 1; icon.Id < 9; icon.Id++) if (Shell_NotifyIcon(1, ref icon)) return true; // NIM_MODIFY
    return false;
  }
  // Where it is, or the error.
  public static string IconPlace(IntPtr window) {
    var icon = new IconName(); icon.Size = Marshal.SizeOf(icon); icon.Window = window;
    int error = 0;
    for (icon.Id = 1; icon.Id < 9; icon.Id++) {
      Box box; error = Shell_NotifyIconGetRect(ref icon, out box);
      if (error == 0) return Text(box);
    }
    return "error 0x" + error.ToString("x8");
  }
  static string Text(Box box) { return box.Left + "," + box.Top + " " + (box.Right - box.Left) + "x" + (box.Bottom - box.Top); }
  // The taskbar, what it hides its icons in, and open menus.
  public static string[] TrayWindows() {
    var all = new List<string>();
    EnumWindows((window, more) => {
      string name = Name(window);
      if (name == "Shell_TrayWnd" || name == "NotifyIconOverflowWindow" || name == "TopLevelWindowForOverflowXamlIsland" || name == "#32768") {
        int pid; Box box; GetWindowThreadProcessId(window, out pid); GetWindowRect(window, out box);
        all.Add(name + " of " + pid + " at " + Text(box) + (IsWindowVisible(window) ? "" : ", hidden"));
      }
      return true;
    }, IntPtr.Zero);
    return all.ToArray();
  }
  // The lasting id of the first monitor, as app\src\monitors.rs has it.
  public static string MonitorId() {
    var screen = new Device(); screen.Size = Marshal.SizeOf(screen);
    for (uint i = 0; EnumDisplayDevices(null, i, ref screen, 0); i++) {
      if ((screen.State & 1) == 0) continue; // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP
      var monitor = new Device(); monitor.Size = Marshal.SizeOf(monitor);
      return EnumDisplayDevices(screen.Name, 0, ref monitor, 1) && monitor.Id != "" ? monitor.Id : screen.Name;
    }
    return null;
  }
}
'@

$player = Join-Path $ownFolder 'resources\bin\frame-rust\frame-tools.exe'

# ---- The desktop ----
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
  # of the old one are still ending.
  foreach ($try in 1..5) {
    $id = Start-WithoutAdmin "$env:SystemRoot\explorer.exe"
    if ((Wait-For 20 { [Desktop]::Shell() -eq $id }) -and -not (Wait-For 15 { [Desktop]::Shell() -ne $id })) { return $id }
    Note "Explorer didn't stay, try $try"
    Get-Process explorer -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep 2
  }
  throw "Explorer doesn't run without admin rights"
}

# ---- What to play ----
function New-Picture($file, $color, [int]$width = 640, [int]$height = 400) {
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $file) | Out-Null
  $drawing = New-Object Drawing.Bitmap $width, $height
  $canvas = [Drawing.Graphics]::FromImage($drawing)
  $canvas.Clear($color)
  $canvas.Dispose()
  # Whatever its name is, it is a PNG otherwise.
  if ($file -like '*.gif') { $drawing.Save($file, [Drawing.Imaging.ImageFormat]::Gif) } else { $drawing.Save($file) }
  $drawing.Dispose()
}
# Three seconds in one color, as an AVI of JPEG pictures: made here, so that no
# video has to be kept or downloaded.
function New-Video($file, $color, [int]$width = 640, [int]$height = 400) {
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $file) | Out-Null
  $drawing = New-Object Drawing.Bitmap $width, $height
  $canvas = [Drawing.Graphics]::FromImage($drawing)
  $canvas.Clear($color)
  $canvas.Dispose()
  $jpeg = New-Object IO.MemoryStream
  $drawing.Save($jpeg, [Drawing.Imaging.ImageFormat]::Jpeg)
  $drawing.Dispose()
  $frame = $jpeg.ToArray()
  $frames = 30
  $odd = $frame.Length % 2 # then a zero follows, which isn't counted
  $each = 8 + $frame.Length + $odd
  $out = New-Object IO.BinaryWriter ([IO.File]::Create($file))
  $text = { param($letters) $out.Write([Text.Encoding]::ASCII.GetBytes($letters)) }
  $numbers = { foreach ($number in $args) { $out.Write([int]$number) } }
  try {
    & $text 'RIFF'; & $numbers (4 + 200 + 12 + $frames * $each + 8 + 16 * $frames); & $text 'AVI '
    & $text 'LIST'; & $numbers 192; & $text 'hdrl'
    & $text 'avih'; & $numbers 56 100000 ($frame.Length * 10) 0 0x10 $frames 0 1 $frame.Length $width $height 0 0 0 0
    & $text 'LIST'; & $numbers 116; & $text 'strl'
    & $text 'strh'; & $numbers 56; & $text 'vidsMJPG'; & $numbers 0 0 0 1 10 0 $frames $frame.Length -1 0 0 ($width + $height * 65536)
    & $text 'strf'; & $numbers 40 40 $width $height (1 + 24 * 65536); & $text 'MJPG'; & $numbers ($width * $height * 3) 0 0 0 0
    & $text 'LIST'; & $numbers (4 + $frames * $each); & $text 'movi'
    foreach ($n in 1..$frames) { & $text '00dc'; & $numbers $frame.Length; $out.Write($frame); if ($odd) { $out.Write([byte]0) } }
    & $text 'idx1'; & $numbers (16 * $frames)
    foreach ($n in 1..$frames) { & $text '00dc'; & $numbers 0x10 (4 + ($n - 1) * $each) $frame.Length }
  } finally { $out.Close() }
}

# ---- The player ----
# All, wherever they are from. The one of RGB Studio is $player.
function Get-Player { Get-Process 'frame-tools' -ErrorAction SilentlyContinue }
# Its window, once that is in one of the desktop's.
function Get-WallpaperWindow([int]$id) {
  [Desktop]::WindowsOf($id) | Where-Object { [Native]::IsWindowVisible($_) -and [Desktop]::Path($_)[1] -match '^(Progman|WorkerW)$' } | Select-Object -First 1
}
# What there is of the app's icon in the tray.
function Get-IconState($window) { "window $window, the taskbar has it: $([Desktop]::HasIcon($window)), place: $([Desktop]::IconPlace($window))" }
# Windows hides a new icon behind the arrow next to the clock, and knows no place
# for it until that is open. Once it is always shown, that also counts for the next
# Explorer.
function Show-Icon($window) {
  $placed = { [Desktop]::IconPlace($window) -notmatch '^error' }
  if (& $placed) { return }
  # As the switch in the settings of Windows does it.
  foreach ($one in Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ErrorAction SilentlyContinue) {
    if ($one.GetValue('ExecutablePath') -like '*\RGB Studio.exe') { Set-ItemProperty -LiteralPath $one.PSPath IsPromoted 1; Note "$($one.PSChildName) is always shown now" }
  }
  if (Wait-For 3 $placed) { return }
  $bar = [Windows.Automation.AutomationElement]::RootElement.FindFirst('Children', (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ClassNameProperty), 'Shell_TrayWnd'))
  $buttons = @(if ($bar) { $bar.FindAll('Descendants', (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ControlTypeProperty), ([Windows.Automation.ControlType]::Button))) })
  Note "buttons of the taskbar: $(($buttons | ForEach-Object { "$($_.Current.Name) [$($_.Current.AutomationId), $($_.Current.ClassName)]" }) -join ' | ')"
  $arrow = $buttons | Where-Object { $_.Current.Name -match 'hidden icons|Notification Chevron' } | Select-Object -First 1
  if ($arrow) {
    $at = $arrow.Current.BoundingRectangle
    [Native]::Click([int]($at.X + $at.Width / 2), [int]($at.Y + $at.Height / 2))
    [void](Wait-For 3 $placed)
    Note "the arrow at $at was clicked: $(Get-IconState $window); $([Desktop]::TrayWindows() -join ' | ')"
  }
}
# Those of a class, wherever they are in it.
function Get-WindowsOfClass([int]$id, $class) { [Desktop]::WindowsOf($id) | Where-Object { [Desktop]::Path($_)[0] -eq $class } }
# Waits until nothing of a family runs any more, its console hosts included.
# Gives the names of those that stayed.
function Wait-Gone($family) {
  $running = { $family | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } }
  [void](Wait-For 20 { -not (& $running) })
  & $running | ForEach-Object { $_.Name }
}
# How much of the screen is in a wallpaper's color, in percent. A video's colors
# are a little off.
function Get-Share($wanted, [int]$off = 12) {
  $file = Join-Path $Out 'wallpaper.png'
  Save-Screenshot $file
  $picture = New-Object Drawing.Bitmap $file
  $count = 0; $all = 0
  for ($y = 0; $y -lt $picture.Height; $y += 8) {
    for ($x = 0; $x -lt $picture.Width; $x += 8) {
      $color = $picture.GetPixel($x, $y); $all++
      if ([math]::Abs($color.R - $wanted.R) + [math]::Abs($color.G - $wanted.G) + [math]::Abs($color.B - $wanted.B) -lt $off) { $count++ }
    }
  }
  $script:middle = "$($picture.GetPixel([int]($picture.Width / 2), [int]($picture.Height / 2)))"
  $picture.Dispose()
  [math]::Round(100 * $count / $all)
}
