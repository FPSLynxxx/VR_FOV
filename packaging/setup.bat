@echo off
setlocal
title VR FOV Setup
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\setup.ps1" %*
set "EXITCODE=%ERRORLEVEL%"
if not "%EXITCODE%"=="0" (
    echo.
    echo Setup exited with code %EXITCODE%.
    pause
)
exit /b %EXITCODE%
