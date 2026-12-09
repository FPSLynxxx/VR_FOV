param(
    [switch]$RemoveUserData,
    [switch]$Quiet
)

$ErrorActionPreference = "Stop"

$installRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\VR FOV"
$desktopDir = [Environment]::GetFolderPath("Desktop")

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  Uninstall VR FOV" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  Install directory: $installRoot"
Write-Host ""

if (-not $Quiet) {
    Write-Host "Remove VR FOV and its shortcuts? [y/N]: " -NoNewline
    $confirm = Read-Host
    if ($confirm -notmatch '^(y|yes)$') {
        Write-Host "Uninstall cancelled."
        exit 0
    }

    if (-not $RemoveUserData) {
        Write-Host "Also delete saved VR_FOV_*.json measurement files and settings? [y/N]: " -NoNewline
        $dataAns = Read-Host
        if ($dataAns -match '^(y|yes)$') {
            $RemoveUserData = $true
        }
    }
}

# Remove Start Menu shortcuts
if (Test-Path -LiteralPath $startMenuDir) {
    Remove-Item -LiteralPath $startMenuDir -Recurse -Force
    Write-Host "  [OK] Removed Start Menu shortcuts." -ForegroundColor Green
}

# Remove Desktop shortcuts
foreach ($lnk in @("VR FOV.lnk", "VR FOV Results Viewer.lnk")) {
    $p = Join-Path $desktopDir $lnk
    if (Test-Path -LiteralPath $p) {
        Remove-Item -LiteralPath $p -Force
        Write-Host "  [OK] Removed Desktop shortcut: $lnk" -ForegroundColor Green
    }
}

# Remove installed program files
foreach ($dirName in @("frontend", "samples")) {
    $d = Join-Path $installRoot $dirName
    if (Test-Path -LiteralPath $d) {
        Remove-Item -LiteralPath $d -Recurse -Force
    }
}

foreach ($fileName in @("README.md", "LICENSE", "Launch-VR-FOV.bat", "Launch-Viewer.bat")) {
    $f = Join-Path $installRoot $fileName
    if (Test-Path -LiteralPath $f) {
        Remove-Item -LiteralPath $f -Force
    }
}

$appDir = Join-Path $installRoot "app"
if (Test-Path -LiteralPath $appDir) {
    foreach ($bin in @("vr-fov.exe", "openvr_api.dll", "OPENVR_LICENSE")) {
        $bf = Join-Path $appDir $bin
        if (Test-Path -LiteralPath $bf) {
            Remove-Item -LiteralPath $bf -Force
        }
    }

    if ($RemoveUserData) {
        Remove-Item -LiteralPath $appDir -Recurse -Force
    }
    else {
        $resultsDir = Join-Path $appDir "results"
        if (Test-Path -LiteralPath $resultsDir) {
            $resItems = Get-ChildItem -LiteralPath $resultsDir -Force -ErrorAction SilentlyContinue
            if (-not $resItems) {
                Remove-Item -LiteralPath $resultsDir -Force
            }
        }
        $remaining = Get-ChildItem -LiteralPath $appDir -Force -ErrorAction SilentlyContinue
        if (-not $remaining) {
            Remove-Item -LiteralPath $appDir -Force
        }
        else {
            Write-Host "  [KEPT] Saved measurement/config files preserved in: $appDir" -ForegroundColor Yellow
        }
    }
}

Write-Host ""
Write-Host "VR FOV has been uninstalled." -ForegroundColor Green

# Clean up scripts folder, Uninstall.bat, and empty install root after this process exits.
# rmdir without /s only removes the folder if it is empty, so preserved user data is never touched.
$scriptsDir = Join-Path $installRoot "scripts"
$uninstallBat = Join-Path $installRoot "Uninstall.bat"
$cleanupCmd = "ping -n 2 127.0.0.1 >nul & rmdir /s /q `"$scriptsDir`" 2>nul & del /f /q `"$uninstallBat`" 2>nul & rmdir /q `"$installRoot`" 2>nul"
Start-Process -FilePath "cmd.exe" -ArgumentList "/c", $cleanupCmd -WindowStyle Hidden | Out-Null
