param(
    [int]$Port = 0,
    [switch]$NoBrowser,
    [string]$FrontendDir = ""
)

$ErrorActionPreference = "Stop"

$packageRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($FrontendDir)) {
    $FrontendDir = Join-Path $packageRoot "frontend"
}

if (-not (Test-Path -LiteralPath $FrontendDir -PathType Container)) {
    Write-Error "Frontend directory not found: $FrontendDir"
    exit 1
}

$rootFull = [System.IO.Path]::GetFullPath($FrontendDir).TrimEnd('\') + '\'
$appDir = Join-Path $packageRoot "app"
$resultsDir = Join-Path $appDir "results"
$samplesDir = Join-Path $packageRoot "samples"

function Get-AvailablePort {
    param([int]$PreferredPort)
    if ($PreferredPort -gt 0) {
        return $PreferredPort
    }

    foreach ($candidate in @(4173, 4174, 4175, 8080, 8173)) {
        $probe = $null
        try {
            $probe = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, $candidate)
            $probe.Start()
            $probe.Stop()
            return $candidate
        }
        catch {
            if ($null -ne $probe) {
                try { $probe.Stop() } catch {}
            }
        }
    }

    $ephemeral = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
    $ephemeral.Start()
    $chosen = ([System.Net.IPEndPoint]$ephemeral.LocalEndpoint).Port
    $ephemeral.Stop()
    return $chosen
}

$mimeTypes = @{
    ".html" = "text/html; charset=utf-8"
    ".htm"  = "text/html; charset=utf-8"
    ".css"  = "text/css; charset=utf-8"
    ".js"   = "application/javascript; charset=utf-8"
    ".mjs"  = "application/javascript; charset=utf-8"
    ".json" = "application/json; charset=utf-8"
    ".svg"  = "image/svg+xml"
    ".png"  = "image/png"
    ".jpg"  = "image/jpeg"
    ".jpeg" = "image/jpeg"
    ".ico"  = "image/x-icon"
    ".txt"  = "text/plain; charset=utf-8"
    ".woff" = "font/woff"
    ".woff2"= "font/woff2"
}

$listenPort = Get-AvailablePort -PreferredPort $Port
$prefix = "http://127.0.0.1:$listenPort/"

$listener = New-Object System.Net.HttpListener
$listener.Prefixes.Add($prefix)

try {
    $listener.Start()
}
catch {
    Write-Error "Failed to start local HTTP server on $prefix : $($_.Exception.Message)"
    exit 1
}

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  VR FOV Results Viewer" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  URL:          $prefix" -ForegroundColor Green
Write-Host "  Results dir:  $resultsDir"
if (Test-Path -LiteralPath $samplesDir) {
    Write-Host "  Sample files: $samplesDir"
}
Write-Host ""
Write-Host "  Open one or more VR_FOV_*.json files in your browser."
Write-Host "  Keep this window open while using the viewer."
Write-Host "  Press Ctrl+C or close this window to stop." -ForegroundColor Yellow
Write-Host "============================================================" -ForegroundColor Cyan

if (-not $NoBrowser) {
    Start-Process $prefix | Out-Null
}

try {
    while ($listener.IsListening) {
        $contextTask = $listener.GetContextAsync()
        while (-not $contextTask.AsyncWaitHandle.WaitOne(250)) {
            if (-not $listener.IsListening) { break }
        }
        if (-not $listener.IsListening) { break }

        $context = $contextTask.GetAwaiter().GetResult()
        $request = $context.Request
        $response = $context.Response

        try {
            $rawPath = [System.Uri]::UnescapeDataString($request.Url.AbsolutePath)
            if ([string]::IsNullOrWhiteSpace($rawPath) -or $rawPath -eq "/") {
                $relPath = "index.html"
            }
            else {
                $relPath = $rawPath.TrimStart('/') -replace '/', '\'
            }

            $candidatePath = [System.IO.Path]::GetFullPath((Join-Path $rootFull $relPath))
            if (-not $candidatePath.StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase)) {
                $response.StatusCode = 403
                $bytes = [System.Text.Encoding]::UTF8.GetBytes("403 Forbidden")
                $response.ContentType = "text/plain; charset=utf-8"
                $response.ContentLength64 = $bytes.Length
                $response.OutputStream.Write($bytes, 0, $bytes.Length)
                $response.Close()
                continue
            }

            if (Test-Path -LiteralPath $candidatePath -PathType Container) {
                if (-not $rawPath.EndsWith("/")) {
                    $response.StatusCode = 301
                    $response.RedirectLocation = "$rawPath/"
                    $response.Close()
                    continue
                }
                $candidatePath = Join-Path $candidatePath "index.html"
            }

            if (-not (Test-Path -LiteralPath $candidatePath -PathType Leaf)) {
                $response.StatusCode = 404
                $bytes = [System.Text.Encoding]::UTF8.GetBytes("404 Not Found")
                $response.ContentType = "text/plain; charset=utf-8"
                $response.ContentLength64 = $bytes.Length
                $response.OutputStream.Write($bytes, 0, $bytes.Length)
                $response.Close()
                continue
            }

            $ext = [System.IO.Path]::GetExtension($candidatePath).ToLowerInvariant()
            $contentType = if ($mimeTypes.ContainsKey($ext)) { $mimeTypes[$ext] } else { "application/octet-stream" }
            $bytes = [System.IO.File]::ReadAllBytes($candidatePath)

            $response.StatusCode = 200
            $response.ContentType = $contentType
            $response.Headers["Cache-Control"] = "no-cache"
            $response.Headers["X-Content-Type-Options"] = "nosniff"
            $response.Headers["X-Frame-Options"] = "DENY"
            $response.ContentLength64 = $bytes.Length
            if ($request.HttpMethod -ne "HEAD") {
                $response.OutputStream.Write($bytes, 0, $bytes.Length)
            }
            $response.Close()
        }
        catch {
            try {
                $response.StatusCode = 500
                $response.Close()
            }
            catch {}
        }
    }
}
finally {
    if ($null -ne $listener) {
        try { $listener.Stop() } catch {}
        try { $listener.Close() } catch {}
    }
}
