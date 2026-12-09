@echo off
setlocal
title VR FOV Results Viewer
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\serve-viewer.ps1" %*
set "EXITCODE=%ERRORLEVEL%"
if not "%EXITCODE%"=="0" (
    echo.
    echo Viewer exited with code %EXITCODE%.
    pause
)
exit /b %EXITCODE%
