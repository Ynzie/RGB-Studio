@echo off
title Build RGB Studio
rem ============================================================
rem  Rebuilds RGB Studio after code changes (about a minute),
rem  then starts it. The app is:  dist\win-unpacked\RGB Studio.exe
rem ============================================================
net session >nul 2>&1
if errorlevel 1 (
    echo Asking for administrator rights...
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
cd /d "%~dp0"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\build.ps1" -Check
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

echo [1/3] Stopping RGB Studio...
taskkill /f /t /im "RGB Studio.exe" >nul 2>&1
taskkill /f /im "OpenRGB.exe" >nul 2>&1
timeout /t 2 /nobreak >nul

echo [2/3] Building...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\build.ps1"
if errorlevel 1 goto failed
if not exist "dist\win-unpacked\RGB Studio.exe" goto failed

echo [3/3] Starting RGB Studio...
start "" "dist\win-unpacked\RGB Studio.exe"
echo.
echo Done. This window closes by itself.
timeout /t 5 >nul
exit /b 0

:failed
echo.
echo *** BUILD FAILED - send this window to Claude. ***
echo     Nothing else was changed.
pause
exit /b 1
