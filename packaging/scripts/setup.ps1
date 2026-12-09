param(
    [string]$InstallDir = "",
    [switch]$CreateDesktopShortcuts,
    [switch]$NoStartMenu,
    [switch]$Quiet
)

$ErrorActionPreference = "Stop"

$sourceRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$defaultInstallDir = Join-Path $env:LOCALAPPDATA "VR-FOV"

function New-Shortcut {
    param(
        [string]$ShortcutPath,
        [string]$TargetPath,
        [string]$WorkingDirectory,
        [string]$Description,
        [string]$Arguments = "",
        [string]$IconLocation = ""
    )

    $parent = Split-Path -Path $ShortcutPath -Parent
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }

    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($ShortcutPath)
    $shortcut.TargetPath = $TargetPath
    if (-not [string]::IsNullOrWhiteSpace($WorkingDirectory)) {
        $shortcut.WorkingDirectory = $WorkingDirectory
    }
    if (-not [string]::IsNullOrWhiteSpace($Description)) {
        $shortcut.Description = $Description
    }
    if (-not [string]::IsNullOrWhiteSpace($Arguments)) {
        $shortcut.Arguments = $Arguments
    }
    if (-not [string]::IsNullOrWhiteSpace($IconLocation)) {
        $shortcut.IconLocation = $IconLocation
    }
    $shortcut.Save()
}

function Copy-TreeClean {
    param(
        [string]$Source,
        [string]$Destination
    )

    if (-not (Test-Path -LiteralPath $Source)) {
        throw "Required package folder missing: $Source"
    }
    if (Test-Path -LiteralPath $Destination) {
        Remove-Item -LiteralPath $Destination -Recurse -Force
    }
    Copy-Item -LiteralPath $Source -Destination $Destination -Recurse -Force
}

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  VR FOV Setup (Windows x64)" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan
Write-Host ""

# Validate source package integrity
$requiredPaths = @(
    (Join-Path $sourceRoot "app\vr-fov.exe"),
    (Join-Path $sourceRoot "app\openvr_api.dll"),
    (Join-Path $sourceRoot "frontend\index.html")
)
foreach ($req in $requiredPaths) {
    if (-not (Test-Path -LiteralPath $req)) {
        Write-Error "Incomplete package: missing $req. Make sure you extracted the entire .zip before running setup."
        exit 1
    }
}

# Resolve install directory
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if ($Quiet) {
        $InstallDir = $defaultInstallDir
    }
    else {
        Write-Host "Install location [$defaultInstallDir]: " -NoNewline
        $entered = Read-Host
        if ([string]::IsNullOrWhiteSpace($entered)) {
            $InstallDir = $defaultInstallDir
        }
        else {
            $InstallDir = [Environment]::ExpandEnvironmentVariables($entered.Trim().Trim('"'))
        }
    }
}

$targetRoot = [System.IO.Path]::GetFullPath($InstallDir)
if ($targetRoot.TrimEnd('\').Equals($sourceRoot.TrimEnd('\'), [System.StringComparison]::OrdinalIgnoreCase)) {
    Write-Error "Install directory cannot be the same as the extracted setup folder ($sourceRoot). Choose another folder or run Launch-VR-FOV.bat / Launch-Viewer.bat directly for portable use."
    exit 1
}

$createStartMenu = -not $NoStartMenu
$createDesktop = [bool]$CreateDesktopShortcuts

if (-not $Quiet) {
    if (-not $NoStartMenu) {
        Write-Host "Create Start Menu shortcuts? [Y/n]: " -NoNewline
        $ans = Read-Host
        if ($ans -match '^(n|no)$') { $createStartMenu = $false }
    }
    if (-not $CreateDesktopShortcuts) {
        Write-Host "Create Desktop shortcuts? [y/N]: " -NoNewline
        $ans = Read-Host
        if ($ans -match '^(y|yes)$') { $createDesktop = $true }
    }
}

Write-Host ""
Write-Host "Installing to: $targetRoot" -ForegroundColor Yellow

if (-not (Test-Path -LiteralPath $targetRoot)) {
    New-Item -ItemType Directory -Path $targetRoot -Force | Out-Null
}

# Preserve existing measurement results & config on upgrade/reinstall
$targetAppDir = Join-Path $targetRoot "app"
$targetResultsDir = Join-Path $targetAppDir "results"
if (-not (Test-Path -LiteralPath $targetAppDir)) {
    New-Item -ItemType Directory -Path $targetAppDir -Force | Out-Null
}
if (-not (Test-Path -LiteralPath $targetResultsDir)) {
    New-Item -ItemType Directory -Path $targetResultsDir -Force | Out-Null
}

# Copy app binaries (without wiping user VR_FOV_*.json or vr_fov_config.json)
Copy-Item -LiteralPath (Join-Path $sourceRoot "app\vr-fov.exe") -Destination (Join-Path $targetAppDir "vr-fov.exe") -Force
Copy-Item -LiteralPath (Join-Path $sourceRoot "app\openvr_api.dll") -Destination (Join-Path $targetAppDir "openvr_api.dll") -Force
if (Test-Path -LiteralPath (Join-Path $sourceRoot "app\OPENVR_LICENSE")) {
    Copy-Item -LiteralPath (Join-Path $sourceRoot "app\OPENVR_LICENSE") -Destination (Join-Path $targetAppDir "OPENVR_LICENSE") -Force
}

# Copy frontend, samples, scripts
Copy-TreeClean -Source (Join-Path $sourceRoot "frontend") -Destination (Join-Path $targetRoot "frontend")
Copy-TreeClean -Source (Join-Path $sourceRoot "scripts") -Destination (Join-Path $targetRoot "scripts")
if (Test-Path -LiteralPath (Join-Path $sourceRoot "samples")) {
    Copy-TreeClean -Source (Join-Path $sourceRoot "samples") -Destination (Join-Path $targetRoot "samples")
}

# Copy root launchers, README, & LICENSE
foreach ($fileName in @("README.md", "LICENSE", "Launch-VR-FOV.bat", "Launch-Viewer.bat")) {
    $srcFile = Join-Path $sourceRoot $fileName
    if (Test-Path -LiteralPath $srcFile) {
        Copy-Item -LiteralPath $srcFile -Destination (Join-Path $targetRoot $fileName) -Force
    }
}

# Create Uninstall.bat in install root
$uninstallBat = @"
@echo off
setlocal
title Uninstall VR FOV
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\uninstall.ps1" %*
exit /b %ERRORLEVEL%
"@
[System.IO.File]::WriteAllText((Join-Path $targetRoot "Uninstall.bat"), $uninstallBat, [System.Text.Encoding]::ASCII)

# Create Start Menu shortcuts
if ($createStartMenu) {
    $startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\VR FOV"
    New-Shortcut `
        -ShortcutPath (Join-Path $startMenuDir "VR FOV.lnk") `
        -TargetPath (Join-Path $targetAppDir "vr-fov.exe") `
        -WorkingDirectory $targetAppDir `
        -Description "Measure VR headset field of view in SteamVR"
    New-Shortcut `
        -ShortcutPath (Join-Path $startMenuDir "VR FOV Results Viewer.lnk") `
        -TargetPath (Join-Path $targetRoot "Launch-Viewer.bat") `
        -WorkingDirectory $targetRoot `
        -Description "Open the local VR FOV results viewer in your web browser"
    New-Shortcut `
        -ShortcutPath (Join-Path $startMenuDir "VR FOV Results Folder.lnk") `
        -TargetPath $targetResultsDir `
        -WorkingDirectory $targetResultsDir `
        -Description "Open folder containing VR_FOV_*.json results files"
    New-Shortcut `
        -ShortcutPath (Join-Path $startMenuDir "Uninstall VR FOV.lnk") `
        -TargetPath (Join-Path $targetRoot "Uninstall.bat") `
        -WorkingDirectory $targetRoot `
        -Description "Uninstall VR FOV"
    Write-Host "  [OK] Start Menu shortcuts created in: $startMenuDir" -ForegroundColor Green
}

# Create Desktop shortcuts
if ($createDesktop) {
    $desktopDir = [Environment]::GetFolderPath("Desktop")
    New-Shortcut `
        -ShortcutPath (Join-Path $desktopDir "VR FOV.lnk") `
        -TargetPath (Join-Path $targetAppDir "vr-fov.exe") `
        -WorkingDirectory $targetAppDir `
        -Description "Measure VR headset field of view in SteamVR"
    New-Shortcut `
        -ShortcutPath (Join-Path $desktopDir "VR FOV Results Viewer.lnk") `
        -TargetPath (Join-Path $targetRoot "Launch-Viewer.bat") `
        -WorkingDirectory $targetRoot `
        -Description "Open the local VR FOV results viewer in your web browser"
    Write-Host "  [OK] Desktop shortcuts created." -ForegroundColor Green
}

# Check for SteamVR presence (informational only)
$steamVrPaths = @(
    (Join-Path ${env:ProgramFiles(x86)} "Steam\steamapps\common\SteamVR"),
    (Join-Path $env:ProgramFiles "Steam\steamapps\common\SteamVR")
)
$steamVrFound = $false
foreach ($p in $steamVrPaths) {
    if (-not [string]::IsNullOrWhiteSpace($p) -and (Test-Path -LiteralPath $p)) {
        $steamVrFound = $true
        break
    }
}

Write-Host ""
Write-Host "Installation complete!" -ForegroundColor Green
Write-Host "  App executable:  $(Join-Path $targetAppDir 'vr-fov.exe')"
Write-Host "  Results Viewer:  $(Join-Path $targetRoot 'Launch-Viewer.bat')"
Write-Host "  Results folder:  $targetResultsDir"
Write-Host "  Uninstaller:     $(Join-Path $targetRoot 'Uninstall.bat')"
if (-not $steamVrFound) {
    Write-Host ""
    Write-Host "Note: SteamVR was not found in the default Steam directory." -ForegroundColor Yellow
    Write-Host "      SteamVR is required to run vr-fov.exe (the Results Viewer works without SteamVR)." -ForegroundColor Yellow
}

if (-not $Quiet) {
    Write-Host ""
    Write-Host "Launch the VR FOV Results Viewer now? [y/N]: " -NoNewline
    $launchAns = Read-Host
    if ($launchAns -match '^(y|yes)$') {
        Start-Process (Join-Path $targetRoot "Launch-Viewer.bat")
    }
    else {
        Write-Host "Press Enter to close setup..."
        Read-Host | Out-Null
    }
}
