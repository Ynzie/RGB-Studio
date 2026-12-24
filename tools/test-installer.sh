#!/bin/bash
# Tries RGB Studio's installer over v1.1.1 on Linux, with Wine. Each case starts
# with a fresh Windows folder. What needs a real Windows (prompts for admin
# rights, taskbar pins, WebView2 itself) can't be seen here.
#
# Needs wine with its 32-bit part, Xvfb, makensis, mingw-w64 (x86_64 and i686),
# exiftool, PowerShell and the Tauri command line tool.
#
#   tools/test-installer.sh stand-in <file.exe>
#       makes a program to build into the installer in place of Microsoft's
#       WebView2 setup:
#   pwsh tools/build.ps1 -Installer -Target x86_64-pc-windows-gnu \
#       -WithoutOpenRGB -WithoutPlayer -WebView2Setup <file.exe>
#   tools/test-installer.sh compile <nsis folder> <new setup>
#       makes the setup once more from the script that build.ps1 has left, with
#       the Windows makensis.exe of Tauri's own NSIS and with Windows paths. It
#       reads some paths in another way than the one on Linux. The folder is the
#       unpacked zip that NSIS_URL in tauri-bundler names.
#   tools/test-installer.sh run <v1.1.1's setup> <new setup> [case ...]
#       The cases with a full or read-only drive need root, for a small tmpfs.
#
# NEWER=<setup> also tries an update from <new setup> to that one.
set -u

GUID=30087bc8-604d-562e-a473-3c6edd703c4b
UNINSTALL='Software\Microsoft\Windows\CurrentVersion\Uninstall'
WEBVIEW2='EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
OWN_FOLDER='C:\users\root\AppData\Local\Programs\RGB Studio'
CASES=(per-user custom-folder all-users no-uninstaller broken-uninstaller failing-uninstaller
  hanging-uninstaller recovering-uninstaller app-closes app-stays one-shortcut-deleted uninstall-first
  webview2-missing webview2-fails webview2-fails-early folder-read-only too-little-space
  exe-in-use-briefly exe-in-use exe-late exe-never file-in-use
  first-install new-over-new new-over-new-all-users other-player both-kinds uninstall uninstall-all-users)

# Does as Microsoft's setup would, unless there is a file C:\wv-fail.
stand_in() {
  local source; source=$(mktemp --suffix=.c)
  cat > "$source" <<'C'
#include <windows.h>
int main(void) {
  HKEY key;
  if (GetFileAttributesW(L"C:\\wv-fail") != INVALID_FILE_ATTRIBUTES) return 5;
  RegCreateKeyExW(HKEY_LOCAL_MACHINE,
    L"SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    0, 0, 0, KEY_WRITE | KEY_WOW64_32KEY, 0, &key, 0);
  RegSetValueExW(key, L"pv", 0, REG_SZ, (const BYTE *)L"143.0.1.2", 20);
  return 0;
}
C
  i686-w64-mingw32-gcc -O1 -s -mwindows -o "$1" "$source"
  rm "$source"
}

# Programs for the cases below.
#   hold.exe <file> <seconds> [gone]: keeps others from writing the file. With
#   "gone" it waits until the file is deleted, and makes it anew.
#   Without arguments it just stays for a minute.
#   third-time.exe: fails twice, then ends well.
#   powershell.exe: ends with the number in C:\says, and leaves in C:\asked for
#   which player it was asked.
helpers() {
  cat > "$WORK/hold.c" <<'C'
#include <windows.h>
#include <shellapi.h>
int main(void) {
  int count; WCHAR **args = CommandLineToArgvW(GetCommandLineW(), &count);
  if (count < 3) { Sleep(60000); return 0; }
  DWORD how = OPEN_EXISTING, access = GENERIC_READ;
  if (count > 3) {
    WCHAR folder[MAX_PATH]; lstrcpyW(folder, args[1]);
    *wcsrchr(folder, L'\\') = 0;
    how = CREATE_NEW; access |= GENERIC_WRITE;
    while (GetFileAttributesW(folder) != INVALID_FILE_ATTRIBUTES) Sleep(1);
    CreateDirectoryW(folder, 0);
  }
  HANDLE file = CreateFileW(args[1], access, FILE_SHARE_READ, 0, how, 0, 0);
  if (file == INVALID_HANDLE_VALUE) return 1;
  CloseHandle(CreateFileW(L"C:\\held", GENERIC_WRITE, 0, 0, CREATE_ALWAYS, 0, 0));
  Sleep(_wtoi(args[2]) * 1000);
  return 0;
}
C
  cat > "$WORK/third-time.c" <<'C'
#include <windows.h>
int main(void) {
  HANDLE file = CreateFileW(L"C:\\tries", FILE_APPEND_DATA, 0, 0, OPEN_ALWAYS, 0, 0);
  DWORD tries = GetFileSize(file, 0), written;
  WriteFile(file, "x", 1, &written, 0);
  return tries < 2;
}
C
  cat > "$WORK/powershell.c" <<'C'
#include <windows.h>
#include <stdio.h>
int main(void) {
  char path[MAX_PATH] = ""; int code = 1;
  FILE *file = fopen("C:\\says", "r");
  if (file) { fscanf(file, "%d", &code); fclose(file); }
  GetEnvironmentVariableA("RGB_STUDIO_PLAYER", path, MAX_PATH);
  if ((file = fopen("C:\\asked", "w"))) { fputs(path, file); fclose(file); }
  return code;
}
C
  local name
  for name in hold third-time powershell; do
    x86_64-w64-mingw32-gcc -O1 -s -mwindows -o "$WORK/$name.exe" "$WORK/$name.c" -lshell32 || exit 1
  done
}

win() {
  env -i HOME=/root PATH=/usr/bin:/bin DISPLAY=:78 LC_ALL=C.UTF-8 WINEPREFIX="$PREFIX" WINEDEBUG=-all \
    WINEDLLOVERRIDES='mscoree=;mshtml=;winemenubuilder.exe=' ARGS="${ARGS:-}" "$@" 2>> "$WORK/wine.log"
}

# A Windows path as one of this system.
unix() { local p=${1#?:}; local drive=${1%%:*}; echo "$PREFIX/drive_${drive,}${p//\\//}"; }

# setup <file> <arguments>: runs it as another program would, arguments as they are.
setup() {
  cp "$1" "$PREFIX/drive_c/setup.exe"
  ARGS=$2 win timeout 300 wine cmd /v:on /c 'start /wait C:\setup.exe !ARGS!'
}

# /reg:64, or a 32-bit reg.exe looks at the keys of 32-bit programs.
reg_add() { win wine reg add "$1" /v "$2" /d "$3" /f /reg:64 >/dev/null; }
reg_get() { win wine reg query "$1" /v "$2" /reg:64 2>/dev/null | iconv -f cp437 -t utf-8 | tr -d "\r" | sed -n "s/^ *$2 *REG_[A-Z]* *//p"; }

fresh() {
  rm -rf "$PREFIX"
  cp -a "$BASE" "$PREFIX"
  data=$(unix 'C:\users\root\AppData\Roaming\rgb-studio')
  desktop=$(unix 'C:\users\root\Desktop\RGB Studio.lnk')
  menu=$(unix 'C:\users\root\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\RGB Studio.lnk')
  shared_desktop=$(unix 'C:\users\Public\Desktop\RGB Studio.lnk')
  shared_menu=$(unix 'C:\ProgramData\Microsoft\Windows\Start Menu\Programs\RGB Studio.lnk')
}

# What the user has, besides the app.
user_data() {
  mkdir -p "$data/peripheral-backups"
  echo '{"theme":"x","unknown":1}' > "$data/settings.json"
  echo '{}' > "$data/peripheral-backups/mouse.json"
  has_data=1
  # Windows' real task can't be made here, only one with the same name.
  cat > "$PREFIX/drive_c/task.xml" <<X
<?xml version="1.0"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task"><Triggers/><Actions Context="Author"><Exec><Command>$1\\RGB Studio.exe</Command></Exec></Actions></Task>
X
  win wine schtasks /create /tn 'RGB Studio' /xml 'C:\task.xml' >/dev/null
  task=$PREFIX/drive_c/windows/system32/tasks/RGB\ Studio
}

# The app adds its defaults to the settings once it runs; the rest stays.
data_kept() {
  grep -q '"theme": *"x"' "$data/settings.json" && grep -q '"unknown": *1' "$data/settings.json" \
    && [ "$(cat "$data/peripheral-backups/mouse.json")" = '{}' ]
}

old_version() { # folder, more arguments
  setup "$OLD" "/S ${2:-}" || fail "v1.1.1 didn't install"
  [ -f "$(unix "$1")/resources/app.asar" ] || fail "v1.1.1 isn't in $1"
  user_data "$1"
}

# A program of Wine under another name.
stand_for() { cp "$PREFIX/drive_c/windows/system32/$1" "$2"; }

fail() { echo "    FAILED: $*"; failed=1; }
check() { local what=$1; shift; if "$@"; then echo "    ok: $what"; else fail "$what"; fi; }
no() { ! "$@"; }

running() { pgrep -f "^[A-Z]:\\\\.*$1" >/dev/null; }
wait_for() { for _ in $(seq 60); do "$@" && return; sleep 0.25; done; return 1; }

log_has() { iconv -f utf-16 -t utf-8 "$data/install.log" | grep -qF -- "$1"; }

entries() {
  local root
  for root in HKCU HKLM 'HKLM\Software\WOW6432Node'; do
    [ "$root" = 'HKLM\Software\WOW6432Node' ] && root="$root${UNINSTALL#Software}" || root="$root\\$UNINSTALL"
    win wine reg query "$root" /s /reg:64 2>/dev/null | grep 'DisplayName .*RGB Studio'
  done
}

link_leads_to() { # link, folder
  [ -f "$1" ] && python3 -I - "$1" "$2" <<'P'
import sys
link = open(sys.argv[1], "rb").read()
has = lambda text: text.encode("utf-16le") in link
# The folder in one piece is what it starts in; the target is a list of names.
# v1.1.1's links have a description, so without it this one was made anew.
sys.exit(not (has(sys.argv[2]) and has("RGB Studio.exe") and not has("Personal all-in-one")))
P
}

# The new version is whole, alone, and running.
new_version() { # folder, hive, version
  local folder; folder=$(unix "$1")
  local version=${3:-$VERSION}
  check "exe is $version" test "$(exiftool -s3 -ProductVersion "$folder/RGB Studio.exe" 2>/dev/null)" = "$version"
  local file
  cmp -s "$ROOT/LICENSE" "$folder/resources/LICENSE.txt" || fail "resources/LICENSE.txt"
  cmp -s "$ROOT/crates/core/src/openrgb/LICENSE-openrgb-sdk" "$folder/resources/LICENSE-openrgb-sdk.txt" || fail "resources/LICENSE-openrgb-sdk.txt"
  for file in bin/sensors.ps1 kraken/nzxt_kraken.py kraken/monsgeek_he.py peripherals/logi_hidpp.py; do
    cmp -s "$ROOT/$file" "$folder/resources/$file" || fail "resources/$file"
  done
  check "helper for Steam is there" test -s "$folder/resources/bin/rgb-steam.exe"
  check "one entry in the list of apps" test "$(entries | wc -l)" = 1
  check "its entry is in $2, for this folder" \
    test "$(reg_get "$2\\$UNINSTALL\\RGB Studio" UninstallString)" = "\"$1\\uninstall.exe\""
  check "no key of v1.1.1 left" test -z "$(reg_get "HKCU\\Software\\$GUID" InstallLocation)$(reg_get "HKLM\\Software\\$GUID" InstallLocation)"
  if [ -n "$has_data" ]; then
    check "the user's data is there" data_kept
    check "scheduled task still there" test -f "$task"
  fi
  check "app was started" wait_for running 'RGB Studio.exe'
}
only_new_files() {
  local left; left=$(cd "$(unix "$1")" && find . -type f | grep -Ev '^\./(RGB Studio\.exe|WebView2Loader\.dll|uninstall\.exe|resources/(LICENSE(-openrgb-sdk)?\.txt|bin/(sensors\.ps1|rgb-steam\.exe)|kraken/(nzxt_kraken|monsgeek_he)\.py|peripherals/logi_hidpp\.py))$')
  check "nothing of the old app left" test -z "$left"
}
own_links() { check "desktop shortcut" link_leads_to "$desktop" "$1"; check "start menu shortcut" link_leads_to "$menu" "$1"; }

update() { setup "$NEW" '/S --force-run'; check "installer ended well" test $? = 0; }

case_per-user() {
  old_version "$OWN_FOLDER"
  update
  new_version "$OWN_FOLDER" HKCU; only_new_files "$OWN_FOLDER"; own_links "$OWN_FOLDER"
}
case_custom-folder() {
  local folder="C:\\Pat's Apps & Größe\\RGB Studio"
  old_version "$folder" "/D=$folder"
  update
  new_version "$folder" HKCU; only_new_files "$folder"; own_links "$folder"
  check "no empty folder in the usual place" test ! -e "$(unix "$OWN_FOLDER")"
}
case_all-users() {
  local folder='C:\Program Files\RGB Studio'
  old_version "$folder" /allusers
  update
  new_version "$folder" HKLM; only_new_files "$folder"
  check "shared desktop shortcut" link_leads_to "$shared_desktop" "$folder"
  check "shared start menu shortcut" link_leads_to "$shared_menu" "$folder"
  check "no shortcuts for one user" test ! -e "$desktop" -a ! -e "$menu"
  check "no empty folder in the usual place" test ! -e "$(unix "$OWN_FOLDER")"
}
case_no-uninstaller() {
  old_version "$OWN_FOLDER"
  rm "$(unix "$OWN_FOLDER\\Uninstall RGB Studio.exe")"
  update
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "said so" log_has 'its uninstaller is missing'
  check "its folder isn't emptied" test -f "$(unix "$OWN_FOLDER\\resources\\app.asar")"
}
case_broken-uninstaller() {
  old_version "$OWN_FOLDER"
  echo 'not a program' > "$(unix "$OWN_FOLDER\\Uninstall RGB Studio.exe")"
  update
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "said so" log_has 'its uninstaller failed (error)'
}
case_failing-uninstaller() {
  old_version "$OWN_FOLDER"
  stand_for reg.exe "$(unix "$OWN_FOLDER\\Uninstall RGB Studio.exe")"
  update
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "said so" log_has 'its uninstaller failed (1)'
}
case_hanging-uninstaller() {
  old_version "$OWN_FOLDER"
  stand_for notepad.exe "$(unix "$OWN_FOLDER\\Uninstall RGB Studio.exe")"
  local start=$SECONDS
  update
  echo "    took $((SECONDS - start)) s"
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "said so" log_has "its uninstaller didn't finish and was stopped"
  check "it doesn't run any more" no running old-uninstaller.exe
}
run_hidden() { win wine "$@" >/dev/null 2>&1 & }
case_recovering-uninstaller() {
  old_version "$OWN_FOLDER"
  cp "$WORK/third-time.exe" "$(unix "$OWN_FOLDER\\Uninstall RGB Studio.exe")"
  update
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "tried three times" test "$(stat -c %s "$PREFIX/drive_c/tries")" = 3
  check "said so" log_has 'its uninstaller failed (1), trying again'
  check "went on after the third" log_has 'removed v1.1.1'
}
case_app-closes() { # as it does in an update
  old_version "$OWN_FOLDER"
  stand_for ping.exe "$(unix "$OWN_FOLDER\\RGB Studio.exe")"
  run_hidden "$OWN_FOLDER\\RGB Studio.exe" -n 6 127.0.0.1
  wait_for running '127.0.0.1' || fail "the stand-in didn't start"
  update
  new_version "$OWN_FOLDER" HKCU; only_new_files "$OWN_FOLDER"
  check "waited for it" log_has 'waiting for RGB Studio to close'
  check "didn't stop it" no log_has 'closing RGB Studio'
}
case_app-stays() {
  old_version "$OWN_FOLDER"
  local backend="$OWN_FOLDER\\resources\\bin\\OpenRGB\\OpenRGB.exe"
  stand_for notepad.exe "$(unix "$OWN_FOLDER\\RGB Studio.exe")"
  mkdir -p "$(dirname "$(unix "$backend")")"
  stand_for notepad.exe "$(unix "$backend")"
  run_hidden "$OWN_FOLDER\\RGB Studio.exe"
  run_hidden "$backend"
  wait_for running 'OpenRGB.exe' || fail "the stand-in didn't start"
  update
  new_version "$OWN_FOLDER" HKCU; only_new_files "$OWN_FOLDER"
  check "stopped it" log_has 'closing RGB Studio'
  check "stopped OpenRGB" no running OpenRGB.exe
}
case_one-shortcut-deleted() {
  old_version "$OWN_FOLDER"
  rm "$desktop"
  update
  new_version "$OWN_FOLDER" HKCU
  check "start menu shortcut" link_leads_to "$menu" "$OWN_FOLDER"
  check "deleted desktop shortcut stays away" test ! -e "$desktop"
  win wineserver -k; sleep 1
  update # and the new version's own update doesn't bring it back either
  check "still away" test ! -e "$desktop"
  check "start menu shortcut stays" link_leads_to "$menu" "$OWN_FOLDER"
}
case_uninstall-first() { # what "Uninstall before installing" on a page does
  setup "$NEW" /S
  setup "$NEW" /P # over the same version, without a click: that uninstalls it first
  check "installer ended well" test $? = 0
  check "exe is $VERSION" test "$(exiftool -s3 -ProductVersion "$(unix "$OWN_FOLDER")/RGB Studio.exe")" = "$VERSION"
  own_links "$OWN_FOLDER"
  rm "$desktop"
  setup "$NEW" /P
  check "deleted desktop shortcut stays away" test ! -e "$desktop"
  check "start menu shortcut stays" link_leads_to "$menu" "$OWN_FOLDER"
}
no_webview2() { win wine reg delete "HKLM\\Software\\WOW6432Node\\Microsoft\\$WEBVIEW2" /f /reg:64 >/dev/null; }
case_webview2-missing() {
  no_webview2
  reg_add "HKCU\\Software\\Microsoft\\$WEBVIEW2" pv 120.0.0.1 # only this user's
  old_version "$OWN_FOLDER"
  update
  new_version "$OWN_FOLDER" HKCU
  check "installed for all users" log_has 'WebView2 143.0.1.2 is there now'
}
case_webview2-fails() {
  no_webview2
  touch "$PREFIX/drive_c/wv-fail"
  old_version "$OWN_FOLDER"
  refused "$OWN_FOLDER"
}
case_webview2-fails-early() { # while the app is still closing
  no_webview2
  touch "$PREFIX/drive_c/wv-fail"
  old_version "$OWN_FOLDER"
  cp "$WORK/hold.exe" "$(unix "$OWN_FOLDER\\RGB Studio.exe")"
  run_hidden "$OWN_FOLDER\\RGB Studio.exe" "$OWN_FOLDER\\resources\\app.asar" 5
  wait_for test -e "$PREFIX/drive_c/held" || fail "the stand-in didn't start"
  setup "$NEW" '/S --force-run'
  check "installer says it failed" test $? != 0
  check "waited for the old one to end" log_has 'waiting for RGB Studio to close'
  check "only the new one runs" test "$(pgrep -fc '^[A-Z]:\\.*RGB Studio.exe')" = 1 -a -z "$(pgrep -f 'app.asar')"
}

# The installer stops before it has changed anything.
refused() { # folder
  cp "$WORK/hold.exe" "$(unix "$1\\RGB Studio.exe")" 2>/dev/null # starts faster and says nothing
  setup "$NEW" '/S --force-run'
  check "installer says it failed" test $? != 0
  check "v1.1.1 is still whole" test -f "$(unix "$1\\resources\\app.asar")" -a -f "$(unix "$1\\Uninstall RGB Studio.exe")"
  check "its entry is still there" test "$(entries | grep -c 1.1.1)" = 1
  check "its shortcuts are still there" test -f "$desktop" -a -f "$menu"
  check "it was started again" wait_for running 'RGB Studio.exe'
  check "doesn't say it is installed" no log_has 'installed, RGB Studio.exe'
}
# A drive of its own, D:, with v1.1.1 on it.
small_drive() {
  DRIVE=$WORK/drive
  mkdir -p "$DRIVE"
  mount -t tmpfs -o size=700m tmpfs "$DRIVE" || { fail "can't make a drive (not root?)"; return 1; }
  ln -s "$DRIVE" "$PREFIX/dosdevices/d:"
  ln -s "$DRIVE" "$PREFIX/drive_d" # for unix()
  old_version 'D:\RGB Studio' '/D=D:\RGB Studio'
  cp "$WORK/hold.exe" "$DRIVE/RGB Studio/RGB Studio.exe"
}
no_drive() { win wineserver -k; sleep 1; umount "$DRIVE"; DRIVE=; }
case_folder-read-only() {
  small_drive || return
  mount -o remount,ro "$DRIVE"
  refused 'D:\RGB Studio'
  check "said so" log_has "can't write to D:\\RGB Studio, nothing was changed"
  no_drive
}
case_too-little-space() {
  small_drive || return
  local free; free=$(df --output=avail -m "$DRIVE" | tail -1)
  fallocate -l $((free - 5))M "$DRIVE/full"
  refused 'D:\RGB Studio'
  check "said so" log_has 'MB are needed, nothing was changed'
  no_drive
}

hold() {
  cp "$WORK/hold.exe" "$PREFIX/drive_c/"
  rm -f "$PREFIX/drive_c/held"
  run_hidden 'C:\hold.exe' "$@"
}
held() { wait_for test -e "$PREFIX/drive_c/held" || fail "the file isn't held"; }
failed_late() { # after the old version was removed
  setup "$NEW" '/S --force-run'
  check "installer says it failed" test $? != 0
  check "says what couldn't be copied" log_has "couldn't be copied: $1"
  check "doesn't say it is installed" no log_has 'installed, RGB Studio.exe'
}
case_exe-in-use-briefly() {
  setup "$NEW" /S
  hold "$OWN_FOLDER\\RGB Studio.exe" 4; held
  update
  new_version "$OWN_FOLDER" HKCU; own_links "$OWN_FOLDER"
  check "waited" log_has 'waiting for another program to let go of RGB Studio.exe'
}
case_exe-in-use() {
  old_version "$OWN_FOLDER"
  cp "$WORK/hold.exe" "$(unix "$OWN_FOLDER\\RGB Studio.exe")"
  hold "$OWN_FOLDER\\RGB Studio.exe" 120; held
  refused "$OWN_FOLDER"
  check "said so" log_has 'RGB Studio.exe is in use by another program, nothing was changed'
}
case_exe-late() { # in use from when the old version is gone, for a moment
  old_version "$OWN_FOLDER"
  hold "$OWN_FOLDER\\RGB Studio.exe" 5 gone
  update
  held
  new_version "$OWN_FOLDER" HKCU; only_new_files "$OWN_FOLDER"; own_links "$OWN_FOLDER"
  check "tried again" log_has 'not copied yet, trying again: RGB Studio.exe'
}
case_exe-never() {
  old_version "$OWN_FOLDER"
  hold "$OWN_FOLDER\\RGB Studio.exe" 120 gone
  failed_late 'RGB Studio.exe'
  held
  check "shortcuts are still there" test -f "$desktop" -a -f "$menu"
}
case_file-in-use() { # one beside the exe
  setup "$NEW" /S
  touch -d 2020-01-01 "$(unix "$OWN_FOLDER\\resources\\kraken\\nzxt_kraken.py")" # of another version
  hold "$OWN_FOLDER\\resources\\kraken\\nzxt_kraken.py" 120; held
  rm "$data/install.log"
  failed_late 'resources\kraken'
  check "app was started all the same" wait_for running 'RGB Studio.exe'
}
case_first-install() {
  update
  new_version "$OWN_FOLDER" HKCU; only_new_files "$OWN_FOLDER"; own_links "$OWN_FOLDER"
}
case_new-over-new() {
  local folder="C:\\Pat's Apps\\RGB Studio"
  setup "$NEW" "/S /D=$folder"
  user_data "$folder"
  update
  new_version "$folder" HKCU; only_new_files "$folder"; own_links "$folder"
  [ -n "${NEWER:-}" ] || return
  win wineserver -k; sleep 1
  setup "$NEWER" '/S --force-run'
  new_version "$folder" HKCU "$(exiftool -s3 -ProductVersion "$NEWER")"; own_links "$folder"
}
case_new-over-new-all-users() {
  local folder='C:\Program Files\RGB Studio'
  setup "$NEW" '/S /AllUsers'
  user_data "$folder"
  update
  new_version "$folder" HKLM
  check "shared desktop shortcut" link_leads_to "$shared_desktop" "$folder"
  check "no shortcuts for one user" test ! -e "$desktop" -a ! -e "$menu"
}
# A program with the name of the wallpaper player runs. Whose it is and closing it
# is up to PowerShell, which isn't here (see run). So this only shows that the
# installer goes on without it, and what it makes of each answer, which a stand-in
# gives. The real thing is in tools/smoke-upgrade.ps1.
case_other-player() {
  local folder="C:\\Pat's Apps\\RGB Studio" at
  mkdir -p "$PREFIX/drive_c/other"
  cp "$WORK/hold.exe" "$PREFIX/drive_c/other/frame-tools.exe"
  setup "$NEW" "/S /D=$folder"
  run_hidden 'C:\other\frame-tools.exe'
  check "it runs" wait_for running 'frame-tools.exe'
  update
  new_version "$folder" HKCU; own_links "$folder"
  check "it still does" running 'frame-tools.exe'
  check "without PowerShell: said so" log_has "couldn't look for wallpaper players that were left (error), going on"
  for at in "$PREFIX"/drive_c/windows/sys*/WindowsPowerShell/v1.0; do cp "$WORK/powershell.exe" "$at/"; done
  answered() { # number, line
    win wineserver -k; sleep 1 # the app, which would have to be waited for
    run_hidden 'C:\other\frame-tools.exe'
    wait_for running 'frame-tools.exe' || fail "the stand-in didn't start"
    rm -f "$data/install.log" "$PREFIX/drive_c/asked"
    echo "$1" > "$PREFIX/drive_c/says"
    update
    check "answer $1: $2" log_has "$2"
    check "answer $1: only one line about it" test "$(iconv -f utf-16 -t utf-8 "$data/install.log" | grep -c 'player\|frame-tools')" = 1
    check "answer $1: asked for the one in the app's folder" test "$(cat "$PREFIX/drive_c/asked")" = "$folder\\resources\\bin\\frame-rust\\frame-tools.exe"
  }
  answered 100 'a frame-tools.exe of another program goes on'
  answered 101 'closed a wallpaper player that was left'
  answered 102 "a wallpaper player that was left can't be closed, going on"
  answered 1 "couldn't look for wallpaper players that were left (1), going on"
}
case_both-kinds() { # v1.1.1 for all users and once more for this one
  local folder='C:\Program Files\RGB Studio'
  old_version "$folder" /allusers
  setup "$OLD" '/S /currentuser'
  [ -d "$(unix "$OWN_FOLDER")" ] || fail "no second copy to remove"
  update
  new_version "$folder" HKLM
  check "second copy is gone" test ! -e "$(unix "$OWN_FOLDER")"
  check "with its shortcuts" test ! -e "$desktop" -a ! -e "$menu"
}
uninstalled() { # folder
  # From a copy that it makes itself, so the first process ends early.
  ARGS=/S win wine "$1\\uninstall.exe" /S
  check "folder is gone" wait_for test ! -e "$(unix "$1")"
  win wineserver -w
  check "no entry left" test -z "$(entries)"
  check "no shortcuts left" test ! -e "$desktop" -a ! -e "$menu" -a ! -e "$shared_desktop" -a ! -e "$shared_menu"
  check "scheduled task is gone" test ! -e "$task"
  check "the user's data is there" data_kept
}
drivers_wrote() {
  local kraken; kraken=$(unix "$1\\resources\\kraken")
  mkdir -p "$kraken/__pycache__"
  touch "$kraken/driver.log" "$kraken/driver.log.old" "$kraken/__pycache__/x.pyc" "$kraken/../peripherals/peripherals.log"
}
case_uninstall() {
  old_version "$OWN_FOLDER"
  update
  check "app was started" wait_for running 'RGB Studio.exe'
  drivers_wrote "$OWN_FOLDER"
  uninstalled "$OWN_FOLDER"
}
case_uninstall-all-users() {
  local folder='C:\Program Files\RGB Studio'
  setup "$NEW" '/S /AllUsers'
  user_data "$folder"
  uninstalled "$folder"
}

compile() { # nsis folder, file to make
  local nsis out; nsis=$(realpath "$1"); out=$(realpath -m "$2")
  ROOT=$(cd "$(dirname "$0")/.." && pwd)
  local script=$ROOT/target/x86_64-pc-windows-gnu/release/nsis/x64
  WORK=$(mktemp -d); PREFIX=$WORK/prefix
  trap 'win wineserver -k; rm -rf "$WORK"' EXIT
  cp -r "$script" "$WORK/script"
  # The paths as they are when it is made on Windows.
  python3 -I - "$WORK/script/installer.nsi" <<'P'
import os, re, sys
text = open(sys.argv[1], encoding="utf-8-sig").read()
def windows(found):
    path = found.group(1)
    if not os.path.exists(path): return found.group(0) # a switch
    return '"Z:' + os.path.normpath(path).replace("/", "\\") + '"'
text = re.sub('"(/[^"]*)"', windows, text)
open(sys.argv[1], "w", encoding="utf-8-sig").write(text)
P
  win wineboot -i >/dev/null 2>&1; win wineserver -w
  (cd "$WORK/script" && win wine "$nsis/makensis.exe" /V2 /INPUTCHARSET UTF8 installer.nsi) \
    || { cat "$WORK/wine.log"; echo "FAILED"; exit 1; }
  cp "$WORK/script/nsis-output.exe" "$out"
  echo "Made $out"
}

run() {
  OLD=$(realpath "$1"); NEW=$(realpath "$2"); shift 2
  [ -n "${NEWER:-}" ] && NEWER=$(realpath "$NEWER")
  ROOT=$(cd "$(dirname "$0")/.." && pwd)
  VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
  WORK=$(mktemp -d); BASE=$WORK/base; PREFIX=$BASE
  Xvfb :78 -screen 0 1280x900x24 -nolisten tcp >/dev/null 2>&1 &
  local display=$! bad=()
  DRIVE=
  trap 'win wineserver -k; kill '"$display"'; [ -z "$DRIVE" ] || umount "$DRIVE"; rm -rf "$WORK"' EXIT
  helpers

  echo "Making a fresh Windows folder..."
  win wineboot -i >/dev/null 2>&1; win wineserver -w
  # Wine's PowerShell does nothing and says that all went well, which v1.1.1's
  # setup takes for "the app is running". Without it, it asks Windows directly.
  rm "$BASE"/drive_c/windows/sys*/WindowsPowerShell/v1.0/powershell.exe
  reg_add "HKLM\\Software\\WOW6432Node\\Microsoft\\$WEBVIEW2" pv 140.0.0.1
  win wineserver -w
  PREFIX=$WORK/case

  for name in "${@:-${CASES[@]}}"; do
    echo "== $name"
    failed=0
    has_data=
    fresh
    "case_$name"
    [ -f "$data/install.log" ] && iconv -f utf-16 -t utf-8 "$data/install.log" | sed 's/^/    | /'
    [ $failed = 0 ] || bad+=("$name")
    win wineserver -k; sleep 1
    [ -z "$DRIVE" ] || no_drive
  done
  echo
  if [ ${#bad[@]} = 0 ]; then echo "All passed."; else echo "Failed: ${bad[*]}"; exit 1; fi
}

case "${1:-}" in
  stand-in) stand_in "$2" ;;
  compile) compile "$2" "$3" ;;
  run) shift; run "$@" ;;
  *) sed -n '2,/^set -u/p' "$0" | sed '$d; s/^# \{0,1\}//' ;;
esac
