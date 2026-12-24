; What RGB Studio's installer does beyond Tauri's own template: it replaces
; v1.1.1, which was made with Electron and has an installer of another kind, and
; it finishes an update without a click.
;
; v1.1.1 and this version start the installer of an update with admin rights and
; "/S --force-run", and end themselves while it is already running.
;
; The template (installer.nsi in tauri-bundler) inserts the macros named
; NSIS_HOOK_... at fixed places. This file itself is read before the template's
; variables exist, so the functions that use them are in macros too.

; Where v1.1.1's installer wrote what it had installed.
!define OLD_GUID "30087bc8-604d-562e-a473-3c6edd703c4b"
!define OLD_KEY "Software\${OLD_GUID}"
!define OLD_UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${OLD_GUID}"

; What tools\build.ps1 has made: Microsoft's small WebView2 installer, and the
; files that go beside the exe. With backslashes, or NSIS on Windows doesn't find
; them.
!define WEBVIEW2_SETUP "${__FILEDIR__}\..\..\dist\MicrosoftEdgeWebview2Setup.exe"
!define RESOURCES "${__FILEDIR__}\..\..\dist\win-unpacked\resources"
!define WEBVIEW2_CLIENT "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

; Times in milliseconds. READER_LIMIT is for each look with PowerShell.
!define OLD_UNINSTALLER_LIMIT 120000
!define WEBVIEW2_LIMIT 600000
!define READER_LIMIT 20000

; Free space to have beyond the size of the files, in MB.
!define SPARE_SPACE 20

; Whether a copy is installed already, of either kind.
Var IsUpgrade
Var OldFolder
Var OldUninstaller
Var OldSwitches
Var HadDesktopShortcut
Var HadStartMenuShortcut
Var WebView2
Var LogFile
Var LogText
Var LogHandle
Var WasClosed
Var Attempt
Var CopyProblem

; A copy that is installed stays for the same users, so there is nothing to ask.
!define MULTIUSER_PAGE_CUSTOMFUNCTION_PRE SkipIfUpgrade
!define MUI_CUSTOMFUNCTION_GUIINIT PrepareWindow

!macro Log TEXT
  StrCpy $LogText "${TEXT}"
  Call WriteLog
!macroend
!define Log "!insertmacro Log"

; ROOT is HKCU or HKLM. Sets $OldUninstaller and $OldFolder, both empty if there
; is no v1.1.1.
!macro ReadOldVersion ROOT
  ReadRegStr $OldUninstaller ${ROOT} "${OLD_UNINSTKEY}" "UninstallString"
  ReadRegStr $OldFolder ${ROOT} "${OLD_KEY}" "InstallLocation"
  Call TidyOldPaths
!macroend

; Copies a folder beside the exe again, only what differs. See CheckCopy.
!macro CopyAgain NAME
  SetOutPath "$INSTDIR\resources\${NAME}"
  ClearErrors
  File /a /r "${RESOURCES}\${NAME}\*"
  ${If} ${Errors}
    StrCpy $CopyProblem "$CopyProblem resources\${NAME}"
  ${EndIf}
!macroend

!macro RemoveOldVersion ROOT MODE SWITCH
  !insertmacro ReadOldVersion ${ROOT}
  ${If} "$OldUninstaller$OldFolder" != ""
    StrCpy $OldSwitches "/S /KEEP_APP_DATA ${SWITCH} --updated"
    ; Its shortcuts and pins stay where the new version takes its place. The
    ; ones of a second copy would lead nowhere.
    ${If} $MultiUser.InstallMode == "${MODE}"
      StrCpy $OldSwitches "$OldSwitches --keep-shortcuts"
    ${EndIf}
    Call RunOldUninstaller

    ; Without its uninstaller's help its entry would stay in Windows' list of
    ; apps. Its folder is never touched.
    ReadRegStr $0 ${ROOT} "${OLD_UNINSTKEY}" "UninstallString"
    ReadRegStr $1 ${ROOT} "${OLD_KEY}" "InstallLocation"
    ${If} "$0$1" != ""
      DeleteRegKey ${ROOT} "${OLD_UNINSTKEY}"
      DeleteRegKey ${ROOT} "${OLD_KEY}"
      ReadRegStr $0 ${ROOT} "${OLD_UNINSTKEY}" "UninstallString"
      ${If} $0 == ""
        ${Log} "removed the old version's entry from the list of apps"
      ${Else}
        ${Log} "the old version's entry can't be removed without admin rights"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

; Closes RGB Studio and OpenRGB by name. Not with everything they started: this
; program was started by the app itself. $0 is 1 if the app still runs after it.
!macro StopAppFunction UN
Function ${UN}StopApp
  nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 = 0
    ${If} ${Silent}
    ${OrIf} $PassiveMode = 1
      !if "${UN}" == ""
        Call WaitForAppToClose
      !endif
    ${Else}
      MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "RGB Studio is running.$\r$\n$\r$\nClick OK to close it and continue." IDOK +2
      Abort
    ${EndIf}
  ${EndIf}

  StrCpy $WasClosed 0
  ${For} $1 1 20
    nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 <> 0
      ${Break}
    ${EndIf}
    !if "${UN}" == ""
      ${If} $1 = 1
        ${Log} "closing RGB Studio"
      ${EndIf}
    !endif
    StrCpy $WasClosed 1
    nsis_tauri_utils::KillProcess "${MAINBINARYNAME}.exe"
    Pop $0
    Sleep 250
  ${Next}

  nsis_tauri_utils::FindProcess "OpenRGB.exe"
  Pop $0
  ${If} $0 = 0
    nsis_tauri_utils::KillProcess "OpenRGB.exe"
    Pop $0
    !if "${UN}" == ""
      ${Log} "closed OpenRGB"
    !endif
  ${EndIf}
  !if "${UN}" == ""
    ${If} $WasClosed = 1
      Call StopSensorReader
    ${EndIf}
  !endif
  Call ${UN}StopPlayers
  Sleep 500 ; Windows lets go of their files a moment later

  nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 = 0
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
FunctionEnd

; The wallpaper players end with the app, a moment later. One that doesn't is
; closed here, but only one of this folder: anyone can have a frame-tools.exe
; of their own. The path goes to PowerShell in a variable, as it can have an
; apostrophe in it. The answer is 100 if there is none, 101 if it was closed and
; 102 if it still runs.
Function ${UN}StopPlayers
  ${For} $1 1 12
    nsis_tauri_utils::FindProcess "frame-tools.exe"
    Pop $0
    ${If} $0 <> 0
      Return
    ${EndIf}
    Sleep 250
  ${Next}
  System::Call 'kernel32::SetEnvironmentVariable(t "RGB_STUDIO_PLAYER", t "$INSTDIR\resources\bin\frame-rust\frame-tools.exe")'
  nsExec::Exec /TIMEOUT=${READER_LIMIT} '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$$find = { Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $$_.ExecutablePath -eq $$env:RGB_STUDIO_PLAYER } }; $$mine = @(& $$find); if ($$mine.Count -eq 0) { exit 100 }; $$mine | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force }; foreach ($$n in 1..12) { if (-not (& $$find)) { exit 101 }; Start-Sleep -Milliseconds 250 }; exit 102"'
  Pop $0
  !if "${UN}" == ""
    ${If} $0 == "100"
      ${Log} "a frame-tools.exe of another program goes on"
    ${ElseIf} $0 == "101"
      ${Log} "closed a wallpaper player that was left"
    ${ElseIf} $0 == "102"
      ${Log} "a wallpaper player that was left can't be closed, going on"
    ${Else}
      ${Log} "couldn't look for wallpaper players that were left ($0), going on"
    ${EndIf}
  !endif
FunctionEnd
!macroend

; The first place in the template where all of its variables exist.
!macro NSIS_HOOK_PREFINISHPAGE
  ; Both shortcuts are made without asking, as before.
  !undef MUI_FINISHPAGE_SHOWREADME
  !undef MUI_FINISHPAGE_SHOWREADME_TEXT
  !undef MUI_FINISHPAGE_SHOWREADME_FUNCTION
  ; The template starts the app without the installer's admin rights, and the app
  ; would ask for them again.
  !undef MUI_FINISHPAGE_RUN_FUNCTION
  !define MUI_FINISHPAGE_RUN_FUNCTION StartApp

  !insertmacro InstallerFunctions
  !insertmacro StopAppFunction ""
  !insertmacro StopAppFunction "un."
!macroend

!macro InstallerFunctions
Function PrepareWindow
  Call FindInstalledCopy
  Call NoteShortcuts
  ; An older version doesn't have to be uninstalled first. That would take its
  ; shortcuts, pins and scheduled task with it.
  ReadRegStr $0 SHCTX "${UNINSTKEY}" "DisplayVersion"
  ${If} $0 != ""
  ${AndIf} $0 != "${VERSION}"
    StrCpy $ReinstallPageCheck 2
  ${EndIf}
FunctionEnd

Function SkipIfUpgrade
  ${If} $IsUpgrade = 1
    Abort
  ${EndIf}
FunctionEnd

; In an update the app is just saving and closing its drivers. Up to 10 s.
Function WaitForAppToClose
  nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 <> 0
    Return
  ${EndIf}
  ${Log} "waiting for RGB Studio to close"
  ${For} $1 1 40
    Sleep 250
    nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 <> 0
      Return
    ${EndIf}
  ${Next}
FunctionEnd

Function StartApp
  SetOutPath "$INSTDIR"
  ClearErrors
  Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
FunctionEnd

; Adds $LogText to a file in the app's data folder, with the time.
Function WriteLog
  DetailPrint "$LogText"
  ${If} $LogFile == ""
    Return
  ${EndIf}
  ${GetTime} "" "L" $R0 $R1 $R2 $R3 $R4 $R5 $R6
  ClearErrors
  FileOpen $LogHandle "$LogFile" a
  ${IfNot} ${Errors}
    FileSeek $LogHandle 0 END
    FileWriteUTF16LE /BOM $LogHandle "$R2-$R1-$R0 $R4:$R5:$R6 $LogText$\r$\n"
    FileClose $LogHandle
  ${EndIf}
  ClearErrors
FunctionEnd

; v1.1.1's temperature reader is a PowerShell that goes on when the app is
; closed by force, and its LibreHardwareMonitor files can't be replaced then.
; Later versions take theirs with them.
Function StopSensorReader
  nsExec::Exec /TIMEOUT=${READER_LIMIT} '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Get-CimInstance Win32_Process | Where-Object { $$_.ProcessId -ne $$PID -and $$_.Name -eq $\'powershell.exe$\' -and $$_.CommandLine -like $\'*\resources\bin\sensors.ps1*$\' } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force }"'
  Pop $0
  ${If} $0 != "0"
    ${Log} "couldn't look for a temperature reader that was left ($0), going on"
  ${EndIf}
FunctionEnd

Function OpenLog
  ; The user's own folder, also when installing for all users.
  SetShellVarContext current
  CreateDirectory "$APPDATA\rgb-studio"
  StrCpy $LogFile "$APPDATA\rgb-studio\install.log"
  ${If} $MultiUser.InstallMode == "AllUsers"
    SetShellVarContext all
  ${EndIf}
FunctionEnd

Function TidyOldPaths
  ; "C:\...\Uninstall RGB Studio.exe" /currentuser
  StrCpy $0 $OldUninstaller 1
  ${If} $0 == '"'
    StrCpy $OldUninstaller $OldUninstaller "" 1
    ${StrLoc} $0 $OldUninstaller '"' ">"
    ${If} $0 != ""
      StrCpy $OldUninstaller $OldUninstaller $0
    ${EndIf}
  ${EndIf}
  ${If} $OldFolder == ""
  ${AndIf} $OldUninstaller != ""
    ${GetParent} $OldUninstaller $OldFolder
  ${EndIf}
  StrCpy $0 $OldFolder 1 -1
  ${If} $0 == "\"
    StrCpy $OldFolder $OldFolder -1
  ${EndIf}
FunctionEnd

; Finds out for whom and where to install: as the copy that is there already.
; Taskbar pins and the scheduled task then still lead to the app.
Function FindInstalledCopy
  StrCpy $IsUpgrade 1

  ; This version's own entry. Choosing the mode also reads its folder.
  ReadRegStr $0 HKCU "${UNINSTKEY}" "UninstallString"
  ${If} $0 != ""
    Call MultiUser.InstallMode.CurrentUser
    Return
  ${EndIf}
  ReadRegStr $0 HKLM "${UNINSTKEY}" "UninstallString"
  ${If} $0 != ""
  ${AndIf} $MultiUser.Privileges == "Admin"
    Call MultiUser.InstallMode.AllUsers
    Return
  ${EndIf}

  ; v1.1.1. Its own updates also preferred the copy for all users.
  !insertmacro ReadOldVersion HKLM
  ${If} $OldFolder != ""
  ${AndIf} $MultiUser.Privileges == "Admin"
    Call MultiUser.InstallMode.AllUsers
    Call UseOldFolder
    Return
  ${EndIf}
  !insertmacro ReadOldVersion HKCU
  ${If} $OldFolder != ""
    Call MultiUser.InstallMode.CurrentUser
    Call UseOldFolder
    Return
  ${EndIf}

  ; Nothing there: for this user only, as before, unless told otherwise.
  StrCpy $IsUpgrade 0
  ClearErrors
  ${GetOptions} $InstallerArgs "/AllUsers" $0
  ${If} ${Errors}
    Call MultiUser.InstallMode.CurrentUser
  ${EndIf}
  ClearErrors
FunctionEnd

; Before anything can remove them: "Uninstall before installing" on a page of the
; template does, too. One that is missing now was deleted by the user.
Function NoteShortcuts
  StrCpy $HadDesktopShortcut 0
  StrCpy $HadStartMenuShortcut 0
  ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    StrCpy $HadDesktopShortcut 1
  ${EndIf}
  ${If} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    StrCpy $HadStartMenuShortcut 1
  ${EndIf}
FunctionEnd

Function UseOldFolder
  ${GetRoot} $OldFolder $0
  ${If} $CmdLineInstallDir == ""
  ${AndIf} ${FileExists} "$0\*.*" ; not a drive that is gone
    StrCpy $INSTDIR $OldFolder
  ${EndIf}
FunctionEnd

; v1.1.1's own uninstaller removes its files and its entry. It is told that this
; is an update, so it keeps the user's data and the scheduled task.
Function RunOldUninstaller
  ${Log} "found v1.1.1 in $OldFolder"
  ${IfNot} ${FileExists} "$OldUninstaller"
    ${Log} "its uninstaller is missing, its other files stay"
    Return
  ${EndIf}
  ${If} ${Silent}
  ${AndIf} $OldSwitches != ""
  ${AndIf} $MultiUser.Privileges != "Admin"
    ${StrLoc} $0 $OldSwitches "/allusers" ">"
    ${If} $0 != ""
      ${Log} "it is installed for all users and would ask for admin rights, so it stays"
      Return
    ${EndIf}
  ${EndIf}

  ; It deletes the whole folder it is given, so that has to be the app's.
  ${GetParent} $OldUninstaller $0
  ${If} $0 != $OldFolder
  ${AndIfNot} ${FileExists} "$OldFolder\${MAINBINARYNAME}.exe"
    StrCpy $OldFolder $0
  ${EndIf}

  ; From a copy, or it couldn't delete itself.
  ClearErrors
  CopyFiles /SILENT "$OldUninstaller" "$PLUGINSDIR\old-uninstaller.exe"
  ${IfNot} ${FileExists} "$PLUGINSDIR\old-uninstaller.exe"
    ${Log} "its uninstaller can't be read, its other files stay"
    Return
  ${EndIf}
  ; Its own updates tried up to five times too: a file may be in use for a moment.
  System::Call 'kernel32::GetTickCount() i .r1'
  ${For} $Attempt 1 5
    ${If} $Attempt > 1
      ${Log} "its uninstaller failed ($0), trying again"
      Sleep 1000
    ${EndIf}
    System::Call 'kernel32::GetTickCount() i .r2'
    IntOp $2 $2 - $1
    IntOp $2 ${OLD_UNINSTALLER_LIMIT} - $2
    ${If} $2 <= 0
      StrCpy $0 "timeout"
      ${Break}
    ${EndIf}
    nsExec::Exec /TIMEOUT=$2 '"$PLUGINSDIR\old-uninstaller.exe" $OldSwitches _?=$OldFolder'
    Pop $0
    ${If} $0 == "0"
    ${OrIf} $0 == "timeout"
      ${Break}
    ${EndIf}
  ${Next}
  ${If} $0 == "0"
    ${Log} "removed v1.1.1"
  ${ElseIf} $0 == "timeout"
    ${Log} "its uninstaller didn't finish and was stopped, going on"
  ${Else}
    ${Log} "its uninstaller failed ($0), going on"
  ${EndIf}
  Delete "$PLUGINSDIR\old-uninstaller.exe"
FunctionEnd

Function CheckFolder
  CreateDirectory "$INSTDIR"
  ClearErrors ; what counts is the file
  FileOpen $0 "$INSTDIR\rgb-studio-setup.tmp" w
  ${If} ${Errors}
    ${Log} "can't write to $INSTDIR, nothing was changed"
    MessageBox MB_ICONSTOP "RGB Studio can't be installed in this folder, because it can't be written to:$\r$\n$\r$\n$INSTDIR" /SD IDOK
    Abort
  ${EndIf}
  FileClose $0
  Delete "$INSTDIR\rgb-studio-setup.tmp"
FunctionEnd

; The files are unpacked in the TEMP folder before they are copied, and most of
; that happens when the old version is gone already.
Function CheckSpace
  IntOp $1 ${ESTIMATEDSIZE} / 1024
  IntOp $1 $1 + ${SPARE_SPACE}
  ${GetRoot} "$TEMP" $2
  ${GetRoot} "$INSTDIR" $3
  ${If} $2 == $3
    IntOp $1 $1 * 2
  ${EndIf}
  StrCpy $4 "$TEMP"
  Call CheckSpaceIn
  StrCpy $4 "$INSTDIR"
  Call CheckSpaceIn
FunctionEnd

; $4 is the folder, $1 how many MB it needs. A drive that doesn't say is fine.
Function CheckSpaceIn
  System::Call 'kernel32::GetDiskFreeSpaceExW(w r4, *l .r0, p 0, p 0) i .r5'
  ${If} $5 = 0
    Return
  ${EndIf}
  System::Int64Op $0 / 1048576
  Pop $0
  ${If} $0 < $1
    ${Log} "$4 has $0 MB free and $1 MB are needed, nothing was changed"
    RMDir "$INSTDIR" ; if it is new
    MessageBox MB_ICONSTOP "There is not enough free space for RGB Studio. $1 MB are needed here:$\r$\n$\r$\n$4" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; Whether the exe can be replaced. A virus scanner may have it open for a moment.
Function CheckExe
  StrCpy $0 1
  ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Return
  ${EndIf}
  SetFileAttributes "$INSTDIR\${MAINBINARYNAME}.exe" NORMAL
  ${For} $1 1 20
    ClearErrors
    FileOpen $2 "$INSTDIR\${MAINBINARYNAME}.exe" a
    ${IfNot} ${Errors}
      FileClose $2
      Return
    ${EndIf}
    ${If} $1 = 1
      ${Log} "waiting for another program to let go of RGB Studio.exe"
    ${EndIf}
    Sleep 500
  ${Next}
  ClearErrors
  StrCpy $0 0
FunctionEnd

; Sets $CopyProblem to what isn't there as it should be, or to nothing.
;
; NSIS leaves out a file that it can't write in a silent install, and goes on. So
; a silent one goes over all of them again. Files with the right time are left
; alone; one that is written late, or can't be, is found here.
Function CheckCopy
  StrCpy $CopyProblem ""
  ${If} ${Silent}
    SetOverwrite ifdiff
    SetOutPath "$INSTDIR"
    ClearErrors
    File "${MAINBINARYSRCPATH}"
    ${If} ${Errors}
      StrCpy $CopyProblem " ${MAINBINARYNAME}.exe"
    ${EndIf}
    !insertmacro CopyAgain "bin"
    !insertmacro CopyAgain "kraken"
    !insertmacro CopyAgain "peripherals"
    SetOverwrite on
    SetOutPath "$INSTDIR"
  ${EndIf}

  ${GetFileVersion} "$INSTDIR\${MAINBINARYNAME}.exe" $0
  ${If} $0 != "${VERSIONWITHBUILD}"
  ${AndIf} $CopyProblem == ""
    StrCpy $CopyProblem " ${MAINBINARYNAME}.exe"
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\resources\bin\sensors.ps1"
  ${OrIfNot} ${FileExists} "$INSTDIR\resources\bin\rgb-steam.exe"
  ${OrIfNot} ${FileExists} "$INSTDIR\resources\kraken\nzxt_kraken.py"
  ${OrIfNot} ${FileExists} "$INSTDIR\resources\kraken\monsgeek_he.py"
  ${OrIfNot} ${FileExists} "$INSTDIR\resources\peripherals\logi_hidpp.py"
  ${OrIfNot} ${FileExists} "$INSTDIR\uninstall.exe"
    StrCpy $CopyProblem "$CopyProblem (files are missing)"
  ${EndIf}
  ClearErrors
FunctionEnd

; Sets $WebView2 to the version of the copy for all users, if there is one.
Function ReadSharedWebView2
  ReadRegStr $WebView2 HKLM "Software\WOW6432Node\${WEBVIEW2_CLIENT}" "pv"
  ${If} $WebView2 == "0.0.0.0" ; what a removed one leaves
    StrCpy $WebView2 ""
  ${EndIf}
FunctionEnd

Function ReadAnyWebView2
  Call ReadSharedWebView2
  ${If} $WebView2 == ""
    ReadRegStr $WebView2 HKCU "Software\${WEBVIEW2_CLIENT}" "pv"
    ${If} $WebView2 == "0.0.0.0"
      StrCpy $WebView2 ""
    ${EndIf}
  ${EndIf}
FunctionEnd

; The page is shown by Microsoft's WebView2. With admin rights the installer tries
; to get the copy for all users, even if there is one for this user: the app runs
; with admin rights, and any program of the user could replace a copy that is only
; theirs. If that fails, theirs is better than no window.
Function InstallWebView2
  ${If} $MultiUser.Privileges == "Admin"
    Call ReadSharedWebView2
  ${Else}
    Call ReadAnyWebView2
  ${EndIf}
  ${If} $WebView2 != ""
    ${Log} "WebView2 $WebView2 is there"
    Return
  ${EndIf}

  ${Log} "installing WebView2"
  File "/oname=$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" "${WEBVIEW2_SETUP}"
  nsExec::Exec /TIMEOUT=${WEBVIEW2_LIMIT} '"$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" /silent /install'
  Pop $0
  Call ReadAnyWebView2
  ${If} $WebView2 != ""
    ${Log} "WebView2 $WebView2 is there now ($0)"
    Return
  ${EndIf}
  ${Log} "WebView2 couldn't be installed ($0), nothing else was changed"
  MessageBox MB_ICONSTOP "RGB Studio needs Microsoft's WebView2, and it couldn't be installed.$\r$\n$\r$\nCheck the internet connection and try again." /SD IDOK
  Abort
FunctionEnd

; What was running before an update that failed should run again.
Function .onInstFailed
  ${Log} "the installation has failed"
  ${If} ${Silent}
    ClearErrors
    ${GetOptions} $InstallerArgs "--force-run" $0
    ${IfNot} ${Errors}
    ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ; It may still be closing, and would take the new start for a second one.
      Call WaitForAppToClose
      ${Log} "starting the version that is there"
      Call StartApp
    ${EndIf}
  ${EndIf}
FunctionEnd
!macroend

!macro NSIS_HOOK_PREINSTALL
  InitPluginsDir
  ${If} ${Silent}
    ; The template has made this folder already, before it was known that the
    ; app belongs in another one. It only goes if it is empty.
    SetOutPath "$PLUGINSDIR"
    RMDir "$INSTDIR"
    Call FindInstalledCopy
    Call NoteShortcuts
  ${EndIf}
  Call OpenLog
  ${Log} "---- installing ${VERSION} to $INSTDIR ($MultiUser.InstallMode, $MultiUser.Privileges)"

  ; First what can fail: the old version is still whole then.
  Call CheckFolder
  Call CheckSpace
  Call InstallWebView2

  Call StopApp
  ${If} $0 = 1
    ${Log} "RGB Studio can't be closed, nothing was changed"
    MessageBox MB_ICONSTOP "RGB Studio is still running and can't be closed.$\r$\n$\r$\nQuit it from its tray icon and try again." /SD IDOK
    Abort
  ${EndIf}

  Call CheckExe
  ${If} $0 = 0
    ${Log} "RGB Studio.exe is in use by another program, nothing was changed"
    MessageBox MB_ICONSTOP "Another program is using RGB Studio.exe.$\r$\n$\r$\nTry again in a moment." /SD IDOK
    Abort
  ${EndIf}

  ${If} $IsUpgrade = 1
    ; The template would bring back the ones the user has deleted.
    StrCpy $NoShortcutMode 1
  ${EndIf}

  SetOutPath "$PLUGINSDIR" ; or the old folder is in use
  !insertmacro RemoveOldVersion HKLM AllUsers /allusers
  !insertmacro RemoveOldVersion HKCU CurrentUser /currentuser
  SetOutPath "$INSTDIR"
  ${Log} "copying files"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${For} $Attempt 1 10
    Call CheckCopy
    ${If} $CopyProblem == ""
    ${OrIfNot} ${Silent} ; the user has been asked about each file
      ${Break}
    ${EndIf}
    ${If} $Attempt = 1
      ${Log} "not copied yet, trying again:$CopyProblem"
    ${EndIf}
    Sleep 1000
  ${Next}

  SetOutPath "$INSTDIR" ; also what the shortcuts start in
  ${If} $IsUpgrade = 1
    StrCpy $NoShortcutMode 0
    ${If} $HadDesktopShortcut = 1
      Call CreateOrUpdateDesktopShortcut
    ${EndIf}
    ${If} $HadStartMenuShortcut = 1
      Call CreateOrUpdateStartMenuShortcut
    ${EndIf}
  ${ElseIfNot} ${Silent}
  ${AndIf} $PassiveMode <> 1
    Call CreateOrUpdateDesktopShortcut ; the other cases are the template's
  ${EndIf}
  ${If} $CopyProblem != ""
    ${Log} "couldn't be copied:$CopyProblem"
    MessageBox MB_ICONSTOP "Some files of RGB Studio couldn't be copied:$CopyProblem$\r$\n$\r$\nRun this setup again." /SD IDOK
    Abort
  ${EndIf}
  ${GetFileVersion} "$INSTDIR\${MAINBINARYNAME}.exe" $0
  ${Log} "installed, RGB Studio.exe is $0"

  ${If} ${Silent}
    ClearErrors
    ${GetOptions} $InstallerArgs "--force-run" $0
    ${IfNot} ${Errors}
      ; Not the template's /R: that starts it without admin rights, and Windows
      ; would ask for them.
      Call StartApp
      ${If} ${Errors}
        ${Log} "RGB Studio couldn't be started"
      ${Else}
        ${Log} "started RGB Studio"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Call un.StopApp
  ; What the drivers have written beside themselves. The user's settings are
  ; elsewhere and stay.
  RMDir /r "$INSTDIR\resources\kraken\__pycache__"
  Delete "$INSTDIR\resources\kraken\*.log"
  Delete "$INSTDIR\resources\kraken\*.log.old"
  RMDir /r "$INSTDIR\resources\peripherals\__pycache__"
  Delete "$INSTDIR\resources\peripherals\*.log"
  Delete "$INSTDIR\resources\peripherals\*.log.old"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The app has registered this task for itself, to start without a prompt.
  ${If} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\schtasks.exe" /delete /tn "RGB Studio" /f'
    Pop $0
  ${EndIf}
  ; With "Delete the application data", also what the browsers of the wallpapers
  ; have stored. The template has done the same for the app's own.
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    FindFirst $0 $1 "$LOCALAPPDATA\rgb-studio\wallpaper-*"
    ${DoWhile} $1 != ""
      RMDir /r "$LOCALAPPDATA\rgb-studio\$1"
      FindNext $0 $1
    ${Loop}
    FindClose $0
    RMDir "$LOCALAPPDATA\rgb-studio"
  ${EndIf}
!macroend
