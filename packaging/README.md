# VR FOV — Windows x64 Release Package

Measure the field of view (FOV) you actually see in a SteamVR headset in the
[WIMFOV](https://boll.itch.io/wimfov)-compatible JSON format, and inspect/compare
your measurements in the included local web frontend.

---

## What's Included

| Path | Description |
| ---- | ----------- |
| `setup.bat` | Interactive Windows installer (installs to `%LOCALAPPDATA%\VR-FOV`, no admin required, creates Start Menu and optional Desktop shortcuts) |
| `Launch-VR-FOV.bat` | Launches the SteamVR measurement app (`app\vr-fov.exe`) |
| `Launch-Viewer.bat` | Starts a local web server (zero dependencies) and opens the Results Viewer frontend in your browser |
| `app\vr-fov.exe` | OpenVR/SteamVR measurement executable (Rust + OpenGL) |
| `app\openvr_api.dll` | OpenVR SDK v2.15.6 runtime library (must stay next to `vr-fov.exe`) |
| `app\OPENVR_LICENSE` | OpenVR SDK license |
| `frontend\` | Production static web frontend (Results Viewer + Data Format docs) |
| `samples\` | Sample `VR_FOV_*.json` result files you can open in the viewer right away |
| `scripts\` | Setup, local viewer server, and uninstall PowerShell scripts |

---

## Requirements

- **OS:** Windows 10 / 11 (64-bit)
- **For measuring FOV (`vr-fov.exe`):** SteamVR installed and a SteamVR-compatible VR headset connected
- **For viewing results (`Launch-Viewer.bat`):** Any modern web browser (no Node.js, Python, or SteamVR required)

---

## Quick Start

> **Important:** Extract the entire `.zip` archive to a normal folder before running `setup.bat` or any launcher. Do not run scripts directly from inside Windows' ZIP preview window.

### Option A — Install with Setup (Recommended)

1. Double-click **`setup.bat`**.
2. Press **Enter** to install to the default per-user location (`%LOCALAPPDATA%\VR-FOV`), or type a custom folder path.
3. Choose whether to create **Start Menu** shortcuts (default: Yes) and **Desktop** shortcuts (default: No).
4. Launch **VR FOV** or **VR FOV Results Viewer** from the Start Menu.

> Existing `VR_FOV_*.json` measurement files and `vr_fov_config.json` in your install folder are preserved when reinstalling or upgrading.

### Option B — Portable Use (No Install)

You can run everything directly from the extracted folder:
- Double-click **`Launch-VR-FOV.bat`** to start measuring in SteamVR.
- Double-click **`Launch-Viewer.bat`** to open the Results Viewer in your browser.

---

## Using the VR FOV App

1. Put on your SteamVR headset and run **VR FOV** (`Launch-VR-FOV.bat` or `app\vr-fov.exe`). SteamVR will start automatically if it is not already running.
2. Keep the **VR FOV desktop window focused** — the app is keyboard-only.
3. Choose an option from the in-headset menu:
   1. **Measure straight-ahead and angular FOV** (records both methods in one run)
   2. **Measure straight-ahead FOV only**
   3. **Points per eye:** 16 points (Full), 8 points (Standard — cardinals + diagonals), or 4 points (Quick — cardinals only)
   4. **Background:** white, gray, dark gray, or black
   5. **Submit an entry** (when a database endpoint is configured)
   6. **Reset all settings**
   7. **Open webpage** (when a webpage URL is configured)
   8. **Exit**

### Keyboard Controls

| Action | Key |
| ------ | --- |
| Choose / select menu item | `Up` / `Down`, `Enter` |
| Change menu setting | `Left` / `Right` |
| Move flashing bar | `Up` / `Down` (hold `Shift` for 5° steps) |
| Confirm point | `Enter` or `Space` |
| Step back a point | `Backspace` or `Delete` |
| Return to menu (discard incomplete session) | `Escape` |

### Saved Files

Measurement files and settings are saved automatically in the `app\` folder:
- `app\results\VR_FOV_<model>.json` — one file per headset model containing all completed sessions (legacy files directly in `app\` are migrated automatically)
- `app\vr_fov_config.json` — saved background, points-per-eye preferences, and optional `modelAliases` (e.g. `"Oculus Quest2": "Meta Quest 3"`)

---

## Using the Results Viewer (Frontend)

1. Run **VR FOV Results Viewer** from the Start Menu or double-click **`Launch-Viewer.bat`**.
2. Your browser will open to a local URL (for example `http://127.0.0.1:4173/`). Keep the small console window open while using the viewer.
3. Click **Open `VR_FOV_*.json` or WIMFOV (`.json` / `.jsonl`) files** and select your results from `app\results\` (or try the example files in `samples\`). WIMFOV exports are converted automatically on load.
4. In the viewer you can:
   - Filter by **Headset** when multiple models are loaded
   - Switch between **Straight ahead** and **Angular** FOV sessions
   - Distinguish **16pt Full**, **8pt Standard**, and **4pt Quick** calibrations via badges and solid vs. hollow dashed plot markers
   - Switch views: **Combined** (both eyes), **Per eye** (side by side), or **Overlaid** (with stereo overlap and sphere coverage)
   - Toggle **Theoretical max FOV** (the headset's render frustum reported by SteamVR)
   - Add session notes (up to 100 characters), rename the headset if SteamVR misreported it, and click **Save `VR_FOV_<model>.json`** to export a clean per-headset JSON file for `app\results\`
   - Open the **Data format** tab for the full JSON schema documentation

---

## Uninstalling

If you installed via `setup.bat`, run **Uninstall VR FOV** from the Start Menu (or double-click `Uninstall.bat` inside the install folder). You will be asked whether to keep or delete your saved `VR_FOV_*.json` measurement files.

---

## Troubleshooting

- **Windows SmartScreen warning:** Because this is an unsigned local build, Windows may show a SmartScreen prompt on first run. Click **More info** -> **Run anyway**.
- **Opening `frontend\index.html` directly shows a blank page:** Modern browsers block ES module scripts over `file://`. Always launch the viewer via **`Launch-Viewer.bat`** (or the Start Menu shortcut) so it is served over `http://127.0.0.1`.
- **Keyboard does not respond in VR:** Click the VR FOV desktop mirror window so it has keyboard focus.
- **PowerShell execution policy error:** `setup.bat` and `Launch-Viewer.bat` automatically pass `-ExecutionPolicy Bypass`. Always use the `.bat` launchers rather than double-clicking `.ps1` files directly.
