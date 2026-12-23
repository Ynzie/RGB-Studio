@echo off
title Publish RGB Studio Update
rem ============================================================
rem  Builds a new version and puts it on GitHub Releases, so every
rem  installed RGB Studio (yours, Kara's) offers it as a one-click
rem  update. Push your code in GitHub Desktop first.
rem ============================================================
net session >nul 2>&1
if errorlevel 1 (
    echo Asking for administrator rights...
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
cd /d "%~dp0"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\build.ps1" -Check -Installer
if errorlevel 1 goto failed
if not exist "bin\OpenRGB\OpenRGB.exe" (
    echo OpenRGB backend missing - downloading it...
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\update-openrgb.ps1"
    if errorlevel 1 goto failed
)
if not exist "bin\frame-rust\frame-tools.exe" (
    echo Wallpaper player missing - downloading it...
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\update-wallpaper-player.ps1"
    if errorlevel 1 goto failed
)

echo Stopping RGB Studio while it builds...
taskkill /f /t /im "RGB Studio.exe" >nul 2>&1
taskkill /f /im "OpenRGB.exe" >nul 2>&1
timeout /t 2 /nobreak >nul

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\publish-update.ps1"
if errorlevel 1 goto failed
echo.
pause
exit /b 0

:failed
echo.
echo *** PUBLISH FAILED - send this window to Claude. ***
pause
exit /b 1
