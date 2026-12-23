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

; Microsoft's small WebView2 installer. tools\build.ps1 puts it there.
!define WEBVIEW2_SETUP "${__FILEDIR__}/../../dist/MicrosoftEdgeWebview2Setup.exe"
!define WEBVIEW2_CLIENT "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

; Times in milliseconds.
!define OLD_UNINSTALLER_LIMIT 120000
!define WEBVIEW2_LIMIT 600000
!define READER_LIMIT 20000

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
        ; In an update it is just saving and closing its drivers.
        ${Log} "waiting for RGB Studio to close"
        ${For} $1 1 40
          Sleep 250
          nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
          Pop $0
          ${If} $0 <> 0
            ${Break}
          ${EndIf}
        ${Next}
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
  Sleep 500 ; Windows lets go of their files a moment later

  nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 = 0
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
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
  nsExec::Exec /TIMEOUT=${OLD_UNINSTALLER_LIMIT} '"$PLUGINSDIR\old-uninstaller.exe" $OldSwitches _?=$OldFolder'
  Pop $0
  ${If} $0 == "0"
    ${Log} "removed v1.1.1"
  ${ElseIf} $0 == "timeout"
    ${Log} "its uninstaller didn't finish and was stopped, going on"
  ${Else}
    ${Log} "its uninstaller failed ($0), going on"
  ${EndIf}
  Delete "$PLUGINSDIR\old-uninstaller.exe"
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

; The page is shown by Microsoft's WebView2. With admin rights the installer
; insists on the copy for all users: the app runs with admin rights, and any
; program of the user could replace a copy that is only theirs.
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
  ${If} ${Silent}
    ClearErrors
    ${GetOptions} $InstallerArgs "--force-run" $0
    ${IfNot} ${Errors}
    ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ${Log} "starting the version that was there"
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
  ${EndIf}
  Call OpenLog
  ${Log} "---- installing ${VERSION} to $INSTDIR ($MultiUser.InstallMode, $MultiUser.Privileges)"

  ; First, because it can fail: the old version is still whole then.
  Call InstallWebView2

  Call StopApp
  ${If} $0 = 1
    ${Log} "RGB Studio can't be closed, nothing was changed"
    MessageBox MB_ICONSTOP "RGB Studio is still running and can't be closed.$\r$\n$\r$\nQuit it from its tray icon and try again." /SD IDOK
    Abort
  ${EndIf}

  StrCpy $HadDesktopShortcut 0
  StrCpy $HadStartMenuShortcut 0
  ${If} $IsUpgrade = 1
    ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
      StrCpy $HadDesktopShortcut 1
    ${EndIf}
    ${If} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      StrCpy $HadStartMenuShortcut 1
    ${EndIf}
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
!macroend
