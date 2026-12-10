# VR FOV

### Disclaimer
## This is not designed to replace WIMFOV, It is meant as a local and or hosted backup in case WIMFOV ever goes down hence data compatibility.

Measure the field of view (FOV) you actually see in a SteamVR headset in the
[WIMFOV](https://boll.itch.io/wimfov)-compatible JSON format, inspect and compare sessions in a
local or hosted web viewer, package a zero-dependency Windows release `.zip`, and optionally collect
community results with a hardened Dockerized **Go + SQLite + Caddy** backend.

### It is currently being hosted at https://vrfov.vanishedmc.com but feel free to host your own or run it locally

---

## Components

| Component | Path | Description |
| --------- | ---- | ----------- |
| **SteamVR App** | `app/` | Rust + OpenGL OpenVR measurement app (`vr-fov.exe` + `openvr_api.dll`). Reads headset model, IPD, and render frustum from SteamVR. |
| **Results Viewer** | `layouts/`, `assets/`, `content/` | Hugo + TypeScript static frontend for plotting combined, per-eye, and overlaid FOV, stereo overlap, sphere coverage, and theoretical max frustum. |
| **Windows Packager** | `packaging/`, `scripts/package-release.ps1` | Builds `dist/VR-FOV-<version>-windows-x64.zip` with `setup.bat`, portable launchers, zero-dependency local HTTP viewer, samples, and `README.md`. |
| **Backend API & DB** | `server/`, `Dockerfile`, `docker-compose.yml`, `Caddyfile` | Hardened Go + pure-Go SQLite (WAL) API (`POST/GET /api/fov`, `GET /api/health`) behind Caddy automatic HTTPS, also serving the Hugo frontend. |

---

## Quick Start (Windows Release `.zip`)

1. Download or build `dist/VR-FOV-0.1.0-windows-x64.zip` and **extract the entire archive** to a folder.
2. **Install (recommended):** Double-click **`setup.bat`** to install to `%LOCALAPPDATA%\VR-FOV` (no admin rights required) with Start Menu and optional Desktop shortcuts. Existing `VR_FOV_*.json` results and settings are preserved on upgrade.
3. **Or run portably:**
   - Double-click **`Launch-VR-FOV.bat`** to measure FOV in SteamVR.
   - Double-click **`Launch-Viewer.bat`** to start the zero-dependency local web server and open the Results Viewer in your browser.

> Opening `frontend/index.html` directly via `file://` is blocked by browser ES-module CORS rules; always use `Launch-Viewer.bat` or the Start Menu shortcut.

---

## Using the SteamVR App

The app renders a keyboard-only menu inside the headset (mirrored to its desktop window). Keep the
desktop window focused while navigating:

| Action | Key |
| ------ | --- |
| Choose / select menu item | `Up` / `Down`, `Enter` |
| Change setting (in menu) | `Left` / `Right` |
| Move flashing bar | `Up` / `Down` (hold `Shift` for 5° steps) |
| Confirm point | `Enter` or `Space` |
| Step back a point (even across eyes/methods) | `Backspace` or `Delete` |
| Return to menu (discard incomplete session) | `Escape` |

### Menu Options

1. **Measure straight-ahead and angular FOV** — records both methods in one run (left straight-ahead, right straight-ahead, left angular, right angular)
2. **Measure straight-ahead FOV only**
3. **Points per eye** — **16 points (Full)**, **8 points (Standard — cardinals + diagonals)**, or **4 points (Quick — cardinals only)**; skipped directions are estimated from neighbouring points and shown as hollow dashed markers in the viewer
4. **Background** — white, gray, dark gray, or black
5. **Submit an entry** — POST a saved session over HTTPS to the configured database
6. **Reset all settings**
7. **Open webpage** — open the configured HTTPS website in your browser
8. **Exit**

### Saved Files & Per-Headset Storage

| File | Contents |
| ---- | -------- |
| `results/VR_FOV_<model>.json` | One file per headset (e.g. `results/VR_FOV_Oculus_Quest2.json`) stored in the `results/` folder next to `vr-fov.exe` (legacy top-level files are migrated automatically). Renamed headset files carrying `reportedModel` are auto-detected on startup. |
| `vr_fov_config.json` | Saved `background`, `measurePoints` (`all`, `cardinal-diagonal`, `cardinal`), and optional `modelAliases` (`{"Oculus Quest2": "Meta Quest 3"}`) for headsets misreported by SteamVR. |

### Converting WIMFOV Data

- **In the browser viewer:** Open any WIMFOV `.jsonl` or `.json` file directly in the Results Viewer; it converts automatically and lets you export clean per-headset `VR_FOV_<model>.json` files.
- **Via CLI:**
  ```powershell
  npm run convert-wimfov -- imports/wimfov/wimfov_raw.jsonl --out results --merge
  ```

---

## Development & Building from Source

### Prerequisites

- **Rust** toolchain (`cargo`, edition 2024) on Windows x64 (for `vr-fov.exe`)
- **Node.js** 22+ (`npm install` installs `hugo-extended` and `typescript`)
- **Docker** (optional, for running the Go + SQLite + Caddy backend)

### Commands

```powershell
# Install frontend dev dependencies
npm install

# Run Hugo dev server (http://localhost:1313)
npm run dev

# Build clean production frontend into public/
npm run build

# Typecheck & run frontend unit tests
npm run typecheck
npm test

# Build & test the Rust OpenVR app
Set-Location app
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

### Packaging a Windows Release `.zip`

```powershell
# Default offline/local build (no remote DB endpoint configured)
npm run package

# Production build with HTTPS endpoints baked into vr-fov.exe
$env:VR_FOV_SUBMIT_ENDPOINT = "https://fov.example.com/api/fov"
$env:VR_FOV_WEBPAGE_URL = "https://fov.example.com/"
npm run package
```

Outputs `dist/VR-FOV-<version>-windows-x64.zip`.

---

## Deploying the Dockerized Go + SQLite Backend

The backend runs a hardened, non-root Go container with embedded pure-Go SQLite (`modernc.org/sqlite`
in WAL mode) behind Caddy automatic TLS 1.3—no database ports are exposed to the host or internet.

```powershell
Copy-Item .env.example .env
# Edit .env and set DOMAIN and a random IP_HASH_SALT
docker compose up -d --build
```

### API Endpoints (Link-Only Access)

Submissions are stored compactly in SQLite (`WITHOUT ROWID`) as a fixed **32-byte `angles_blob`**
(16 `uint8` left-eye angles + 16 `uint8` right-eye angles; `both` is derived on read via
`max(left, right)`), cutting per-row payload storage by ~10–15x compared to raw JSON. There is **no
public listing endpoint**—entries are accessible **by link only** using a 128-bit random capability
token (`fov_<22 chars>`).

| Endpoint | Behavior |
| -------- | -------- |
| `POST /api/fov` | Validates 3-eye WIMFOV payloads (16 angles `0..=180`, verifies `both[i] == max(left[i], right[i])`, `8 KiB` body cap, per-IP rate limiting, `Idempotency-Key` deduplication). If an `Authorization: Bearer <uploadToken>` header is sent, links the upload to that Discord user. Returns `{"id":"fov_...", "url":"/?id=fov_..."}`. |
| `GET /api/fov/{id}` | Link-only lookup by unguessable 128-bit ID. Reconstructs the full 3-eye `FovRecord` JSON on the fly with `X-Robots-Tag: noindex, nofollow` and `Cache-Control: private, no-store`. Opening `/?id=fov_...` in the browser loads that submission directly in the Results Viewer. |
| `DELETE /api/fov/{id}` | Requires Discord sign-in; atomically deletes the submission **only if owned by the signed-in Discord user** (`204 No Content`, or `404` otherwise). |
| `GET /auth/discord/login`, `GET /auth/discord/callback`, `POST /auth/logout` | Discord OAuth2 (`identify` scope only) with `HttpOnly; SameSite=Lax; Secure` DB-backed session cookies and CSRF checks. |
| `GET /api/me`, `GET /api/me/submissions`, `POST/DELETE /api/me/token` | Authenticated user status, owner-only list of your own uploads, and personal `vr-fov.exe` upload token generation/revocation (stored hashed with SHA-256). |
| `GET /api/health` | Pings SQLite and returns `200 {"status":"ok"}`. |

### Discord OAuth2 Setup (Optional)

1. Create an application in the [Discord Developer Portal](https://discord.com/developers/applications) and add `https://<YOUR_DOMAIN>/auth/discord/callback` under **OAuth2 → Redirects**.
2. Set `PUBLIC_BASE_URL`, `DISCORD_CLIENT_ID`, and `DISCORD_CLIENT_SECRET` in `.env` and restart `docker compose up -d --build`.
3. Sign in with Discord on the site, click **Generate app token**, and add `"uploadToken": "vrfov_..."` to `app/vr_fov_config.json` (or set `VR_FOV_UPLOAD_TOKEN`). Future uploads from `vr-fov.exe` will appear under **My Uploads** with one-click share links and delete buttons.

### Security Highlights

- **Client (`app/src/store.rs`):** Enforces `https://`-only URLs for both submission and browser launch, blocks HTTP redirects (`max_redirects(0)`), sets granular connect/read/global timeouts, validates payloads pre-flight, sends `Idempotency-Key`, retries only transient network/429/5xx errors, caps response reads at `16 KiB`, and sanitizes `remote_id` and error messages.
- **Server (`server/` + `docker-compose.yml`):** Non-root `USER 10001:10001`, `read_only: true` root filesystem, `cap_drop: [ALL]`, `no-new-privileges`, internal-only Docker network, strict JSON decoding (`DisallowUnknownFields`), parameterized SQLite queries, and salted daily-rotating IP hashes (no raw IPs stored).

---

## License

Licensed under the [MIT License](LICENSE).

### Third-Party Licenses

- OpenVR SDK v2.15.6 (`app/vendor/openvr_api.dll`) — BSD 3-Clause, see [app/vendor/OPENVR_LICENSE](app/vendor/OPENVR_LICENSE).
