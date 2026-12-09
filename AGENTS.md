# VR FOV — Project Agent Guide (`AGENTS.md`)

SteamVR (OpenVR) headset field-of-view measurement app (Rust + OpenGL) paired with a Hugo + TypeScript results viewer and Windows release packager.

## Architecture & Key Entry Points

| Area | Path | Role |
| ---- | ---- | ---- |
| OpenVR app | [app/src/main.rs](file:///D:/PiCode/VR_FOV/app/src/main.rs) | Main loop, keyboard-only in-headset/mirror menu, measurement phases |
| Storage & config | [app/src/store.rs](file:///D:/PiCode/VR_FOV/app/src/store.rs) | Reads/writes `results/VR_FOV_<model>.json` (auto-migrating legacy top-level files + resolving `modelAliases` / renamed `reportedModel` files) and `vr_fov_config.json` |
| WIMFOV converter | [assets/ts/fov/wimfov.ts](file:///D:/PiCode/VR_FOV/assets/ts/fov/wimfov.ts), [scripts/convert-wimfov.ts](file:///D:/PiCode/VR_FOV/scripts/convert-wimfov.ts) | Converts WIMFOV `.jsonl` / `.json` data to `VR_FOV_<model>.json` (both in-browser and via `npm run convert-wimfov`) |
| OpenVR vendor DLL | [app/vendor/openvr_api.dll](file:///D:/PiCode/VR_FOV/app/vendor/openvr_api.dll) | OpenVR SDK v2.15.6 runtime DLL copied beside `vr-fov.exe` by [app/build.rs](file:///D:/PiCode/VR_FOV/app/build.rs) |
| Frontend site | [layouts/baseof.html](file:///D:/PiCode/VR_FOV/layouts/baseof.html), [assets/ts/main.ts](file:///D:/PiCode/VR_FOV/assets/ts/main.ts), [assets/ts/plot.ts](file:///D:/PiCode/VR_FOV/assets/ts/plot.ts) | Hugo static site + TypeScript FOV plotter and JSON editor |
| Fixtures & tests | [tests/format.test.ts](file:///D:/PiCode/VR_FOV/tests/format.test.ts), `tests/fixtures/VR_FOV_*.json` | Format unit tests and sample headset measurement files |
| Packaging templates | [packaging/README.md](file:///D:/PiCode/VR_FOV/packaging/README.md), [packaging/setup.bat](file:///D:/PiCode/VR_FOV/packaging/setup.bat), [packaging/scripts/setup.ps1](file:///D:/PiCode/VR_FOV/packaging/scripts/setup.ps1), [packaging/scripts/serve-viewer.ps1](file:///D:/PiCode/VR_FOV/packaging/scripts/serve-viewer.ps1), [packaging/scripts/uninstall.ps1](file:///D:/PiCode/VR_FOV/packaging/scripts/uninstall.ps1) | Windows release installer, zero-dependency local HTTP viewer server, and uninstaller |
| Release packager | [scripts/package-release.ps1](file:///D:/PiCode/VR_FOV/scripts/package-release.ps1) | Builds Rust release binary + clean production Hugo frontend and zips `dist/VR-FOV-<version>-windows-x64.zip` |
| Go + SQLite backend | [server/main.go](file:///D:/PiCode/VR_FOV/server/main.go), [server/auth.go](file:///D:/PiCode/VR_FOV/server/auth.go), [server/db.go](file:///D:/PiCode/VR_FOV/server/db.go), [server/validate.go](file:///D:/PiCode/VR_FOV/server/validate.go), [server/ratelimit.go](file:///D:/PiCode/VR_FOV/server/ratelimit.go), [Dockerfile](file:///D:/PiCode/VR_FOV/Dockerfile), [docker-compose.yml](file:///D:/PiCode/VR_FOV/docker-compose.yml) | Hardened Dockerized Go API (`POST /api/fov`, link-only `GET /api/fov/{id}`, Discord OAuth2 owner `DELETE /api/fov/{id}` & personal upload tokens) + compact 32-byte BLOB pure-Go SQLite (WAL) + Caddy TLS + Hugo static hosting |

## Commands

```powershell
# Rust OpenVR app
Set-Location D:\PiCode\VR_FOV\app
cargo build --release
cargo test

# Hugo + TypeScript frontend
Set-Location D:\PiCode\VR_FOV
npm run dev         # Hugo dev server on http://localhost:1313
npm run build       # Production site into public/
npm run typecheck   # TypeScript check
npm test            # Node test runner on tests/**/*.test.ts
npm run convert-wimfov -- <file.jsonl> --out <dir> --merge

# Build full Windows release zip (app + frontend + setup + README)
npm run package     # Outputs dist/VR-FOV-<version>-windows-x64.zip

# Dockerized Go + SQLite backend + Caddy HTTPS + Hugo frontend
$env:DOMAIN = "fov.example.com"
docker compose up -d --build
```

## Project Invariants & Gotchas

- **Keep `openvr_api.dll` next to `vr-fov.exe`:** `vr-fov.exe` dynamically loads `openvr_api.dll` at runtime and saves `VR_FOV_<model>.json` / `vr_fov_config.json` in its own directory (`app/` inside the release package).
- **Serve the frontend over HTTP, not `file://`:** Hugo outputs ES module scripts (`<script type="module">`) and root-relative asset URLs (`/js/...`, `/css/...`, `/format/`). The release package includes `Launch-Viewer.bat` -> [packaging/scripts/serve-viewer.ps1](file:///D:/PiCode/VR_FOV/packaging/scripts/serve-viewer.ps1) using .NET `HttpListener` so end users need no Node.js or Python.
- **Clean production builds for packaging:** Always build the packaged frontend with `hugo --minify --environment production --cleanDestinationDir` into staging rather than copying `public/` (which may contain `hugo server` `livereload.js` scripts and stale fingerprinted JS bundles).
- **Preserve user data on reinstall:** [packaging/scripts/setup.ps1](file:///D:/PiCode/VR_FOV/packaging/scripts/setup.ps1) updates binaries in `<InstallDir>\app\` without deleting existing `VR_FOV_*.json` or `vr_fov_config.json` files.
- **Hardened website DB connection:** [app/src/store.rs](file:///D:/PiCode/VR_FOV/app/src/store.rs) enforces `https://`-only URLs (configurable at build time via `VR_FOV_SUBMIT_ENDPOINT` and `VR_FOV_WEBPAGE_URL`), blocks HTTP redirects (`max_redirects(0)`), validates payloads pre-flight, sends `Idempotency-Key: vr-fov-<record.id>`, retries only transient network/429/5xx errors with bounded backoff, caps response reads at 16 KiB, and sanitizes `remote_id` and error text.
