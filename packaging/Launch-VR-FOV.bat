@echo off
setlocal
cd /d "%~dp0app"
if not exist "%~dp0app\vr-fov.exe" (
    echo Error: vr-fov.exe was not found in "%~dp0app".
    pause
    exit /b 1
)
start "" "%~dp0app\vr-fov.exe"
exit /b 0
