param(
    [switch]$SkipRustBuild,
    [switch]$SkipSiteBuild,
    [string]$OutputDir = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$pkgJsonPath = Join-Path $repoRoot "package.json"
$pkg = Get-Content -LiteralPath $pkgJsonPath -Raw | ConvertFrom-Json
$version = if ($pkg.version) { $pkg.version } else { "0.1.0" }

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repoRoot "dist"
}

$packageName = "VR-FOV-$version-windows-x64"
$stageDir = Join-Path $OutputDir $packageName
$zipPath = Join-Path $OutputDir "$packageName.zip"

Write-Host "Packaging $packageName ..." -ForegroundColor Cyan

# 1. Build Rust release binary (vr-fov.exe + openvr_api.dll)
$appSrcDir = Join-Path $repoRoot "app"
$exePath = Join-Path $appSrcDir "target\release\vr-fov.exe"
$dllPath = Join-Path $appSrcDir "target\release\openvr_api.dll"
$licensePath = Join-Path $appSrcDir "vendor\OPENVR_LICENSE"

if (-not $SkipRustBuild) {
    Write-Host "[1/4] Building Rust release binary (cargo build --release)..." -ForegroundColor Yellow
    Push-Location $appSrcDir
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
}

foreach ($required in @($exePath, $dllPath, $licensePath)) {
    if (-not (Test-Path -LiteralPath $required)) {
        throw "Required app artifact missing: $required"
    }
}

# 2. Prepare clean staging directory
Write-Host "[2/4] Preparing staging folder: $stageDir" -ForegroundColor Yellow
if (-not (Test-Path -LiteralPath $OutputDir)) {
    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
}
if (Test-Path -LiteralPath $stageDir) {
    Remove-Item -LiteralPath $stageDir -Recurse -Force
}
New-Item -ItemType Directory -Path (Join-Path $stageDir "app") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $stageDir "frontend") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $stageDir "samples") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $stageDir "scripts") -Force | Out-Null

# 3. Build production Hugo frontend directly into staging/frontend
$frontendDest = Join-Path $stageDir "frontend"
if (-not $SkipSiteBuild) {
    Write-Host "[3/4] Building production Hugo frontend..." -ForegroundColor Yellow
    Push-Location $repoRoot
    try {
        $hugoBin = Join-Path $repoRoot "node_modules\.bin\hugo.cmd"
        if (Test-Path -LiteralPath $hugoBin) {
            & $hugoBin --minify --environment production --cleanDestinationDir --destination $frontendDest
        }
        else {
            & npx hugo --minify --environment production --cleanDestinationDir --destination $frontendDest
        }
        if ($LASTEXITCODE -ne 0) {
            throw "Hugo production build failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
}
else {
    $publicDir = Join-Path $repoRoot "public"
    if (-not (Test-Path -LiteralPath (Join-Path $publicDir "index.html"))) {
        throw "SkipSiteBuild specified, but $publicDir\index.html does not exist."
    }
    Copy-Item -Path (Join-Path $publicDir "*") -Destination $frontendDest -Recurse -Force
}

if (-not (Test-Path -LiteralPath (Join-Path $frontendDest "index.html"))) {
    throw "Frontend build failed: index.html missing in $frontendDest"
}

# 4. Copy binaries, samples, setup, launchers, and README
Write-Host "[4/4] Copying release files and creating zip archive..." -ForegroundColor Yellow
Copy-Item -LiteralPath $exePath -Destination (Join-Path $stageDir "app\vr-fov.exe") -Force
Copy-Item -LiteralPath $dllPath -Destination (Join-Path $stageDir "app\openvr_api.dll") -Force
Copy-Item -LiteralPath $licensePath -Destination (Join-Path $stageDir "app\OPENVR_LICENSE") -Force
if (Test-Path -LiteralPath (Join-Path $repoRoot "LICENSE")) {
    Copy-Item -LiteralPath (Join-Path $repoRoot "LICENSE") -Destination (Join-Path $stageDir "LICENSE") -Force
}

$fixturesDir = Join-Path $repoRoot "tests\fixtures"
if (Test-Path -LiteralPath $fixturesDir) {
    Get-ChildItem -LiteralPath $fixturesDir -Filter "VR_FOV_*.json" | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $stageDir "samples\$($_.Name)") -Force
    }
}

$packagingDir = Join-Path $repoRoot "packaging"
foreach ($rootFile in @("README.md", "setup.bat", "Launch-VR-FOV.bat", "Launch-Viewer.bat")) {
    $src = Join-Path $packagingDir $rootFile
    if (-not (Test-Path -LiteralPath $src)) {
        throw "Missing packaging file: $src"
    }
    Copy-Item -LiteralPath $src -Destination (Join-Path $stageDir $rootFile) -Force
}

Get-ChildItem -LiteralPath (Join-Path $packagingDir "scripts") -Filter "*.ps1" | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $stageDir "scripts\$($_.Name)") -Force
}

# Build zip with top-level folder included
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stageDir,
    $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $true
)

$zipItem = Get-Item -LiteralPath $zipPath
Write-Host ""
Write-Host "Release package created successfully:" -ForegroundColor Green
Write-Host "  Folder: $stageDir"
Write-Host "  Zip:    $zipPath ($([Math]::Round($zipItem.Length / 1KB, 1)) KB)"
