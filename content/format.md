---
title: "Data format"
---

Each payload uses the fields of [What is my Field of View?](https://boll.itch.io/wimfov)
(WIMFOV), so entries from both tools can be compared, plus `eye`, `gaze` and `points`,
which WIMFOV does not have. A session measures the left eye, then the right eye; a third
payload, `both`, combines them. All three share `gaze` and `points`.

```json
{
  "values": "52,49,57,48,50,52,50,47,51,50,54,55,54,49,48,49",
  "model": "Oculus Quest2",
  "family": "OpenVR",
  "ipd": 6300,
  "zoom": 1000,
  "eye": "both",
  "gaze": "fixed",
  "points": 16
}
```

| Field    | Meaning |
| -------- | ------- |
| `values` | Comma-separated whole-degree angles, measured from straight ahead, in the order below. |
| `model`  | The HMD's `Prop_ModelNumber_String` from SteamVR, the value Unity reports on OpenVR. |
| `family` | Always `OpenVR`. |
| `ipd`    | Distance between SteamVR's left and right eye-to-head transforms in units of 10 µm (63.0 mm = `6300`), read when the session completes. |
| `zoom`   | FOV zoom factor ×1000. OpenVR has no zoom factor, so this is always `1000` (Unity's default of 1.0). |
| `eye`    | `left` or `right`: measured with only that eye open. `both`: not measured; per value, the larger of `left` and `right` (what either eye sees). WIMFOV measures `both` directly instead. |
| `gaze`   | `fixed`: looking at the center marker (straight-ahead FOV). `follow`: looking at the indicator, head still (angular FOV). Payloads without it are `fixed`. |
| `points` | Points measured, always the first indices. `16`: all. `8`: fast measure, cardinals and diagonals (0–7). `4`: fast measure, cardinals only (0–3); each diagonal is first estimated from the two cardinals 45° away. Each of 8–15 is then estimated from its two neighbours 22.5° away. Estimates are the mean of the two, rounded half up. Payloads without it are `16`. |

## Value order

The first four values are the cardinal directions, the next four the diagonals,
and the last eight the points in between.

```
           0
    8      |      15
  4        |        7
 9         |         14
1 -------- + -------- 3
10         |         13
  5        |        6
   11      |      12
           2
```

## Measurement

Every pixel's direction is computed from SteamVR's raw projection for that eye, rotated
into head space by that eye's own eye-to-head transform, so each eye's angle is measured
from its own render pose, toward straight ahead, and canted displays do not skew it. The
indicator is head-locked at infinity, so the eye's offset from the head center adds no
parallax; the theoretical max uses the same per-eye geometry.

The indicator is a narrow bar (1.5° across) whose inner edge sits exactly at the current
angle and which extends outward from there, so seeing any part of it means that angle is
visible. It moves in 1° steps (Shift: 5°). You move it out until it disappears, then back in
until it is just visible, and confirm: a value is the last angle you still saw, so it can
fall short of the true edge by under 1° but never exceeds it. With
`fixed` gaze the eye stays on the center marker and sees the indicator peripherally; with
`follow` it turns toward the indicator while the head stays still, which reaches further.

Menus and instructions show in both eyes. While measuring, both eyes see the center marker
and the short direction line; only the measured eye sees the flashing bar. The bar flashes
once per second. A session is saved only when every point of every method is done.

## Stereo overlap

Each session also stores `stereoOverlap`, derived from the center horizontal values
(indices 1 and 3) of the `left` and `right` payloads. Each eye sees from `left` degrees on
the left to `right` degrees on the right of straight ahead; the overlap is the span both
eyes cover, and `percent` is that span as a share of the span either eye covers.

```json
"stereoOverlap": { "degrees": 94, "percent": 87.0 }
```

With the left eye at 55° left / 47° right and the right eye at 47° left / 53° right, both
eyes see 47° + 47° = 94° of the 55° + 53° = 108° total: 87.0%.

## Sphere coverage

`sphereCoverage` holds, per `left`, `right` and `both`, the percentage of the full sphere
(4π steradians) inside that measured outline, to one decimal. Between neighboring points
the angle from straight ahead is interpolated linearly in azimuth, and the solid angle is
the integral of 1 − cos(angle) over azimuth. A constant 90° outline is a hemisphere: 50%.

```json
"sphereCoverage": { "left": 16.3, "right": 16.3, "both": 18.3 }
```

## Theoretical max FOV

`theoreticalMax` is the area each eye's render frustum covers, from the headset's SteamVR
configuration: the raw projection (`GetProjectionRaw`) rotated by the eye-to-head transform,
so canted displays are included. For every `stepDegrees` of azimuth, clockwise from
straight up, it stores the largest angle from straight ahead inside the frustum (0.1°);
`both` is the larger of the two eyes. The hidden-area mask is not applied, so frustum
corners the headset never lights up still count. The viewer can draw it as an overlay.
Sessions imported from WIMFOV have no `theoreticalMax`, since WIMFOV does not record the
projection.

```json
"theoreticalMax": { "stepDegrees": 5.0, "left": [55.8, ...], "right": [...], "both": [...] }
```

## Submission

Results are saved per headset to `VR_FOV_<model>.json` next to the executable, where
`<model>` is the model with every run of characters other than letters, digits and `-`
replaced by `_` (`Oculus Quest2` → `VR_FOV_Oculus_Quest2.json`). Each entry holds one
session: its time, its `payloads` (`left`, `right`, `both`), its `stereoOverlap`,
`sphereCoverage`, `theoreticalMax` and `notes`, and its submission status. Only the
payloads are submitted.

`notes` is free text of at most 100 characters, empty when the app saves a session. Edit it
in the viewer and save; the browser downloads `VR_FOV_<headset name>.json`.

The headset name can be edited in the viewer too, for when SteamVR reports a generic or
wrong model. It changes `model` in every payload of that headset's sessions in the file and
keeps SteamVR's name in the entry's `reportedModel`. The download name follows the edited
headset name, with spaces and filename-unsafe characters replaced by underscores.
The browser does not rename or delete the original local file. The native app still looks
for SteamVR's original filename; to use the edited data there, keep a copy under that name
next to the executable before starting the app.

The menu's "Submit an entry" lists the connected headset's saved sessions, newest first;
the chosen one's payloads are sent as one JSON array in a `POST` to the database. Any 2xx
response counts as accepted (`submitted`) and a JSON body with a string `id` is stored
with the entry; errors mark it `failed`, and it can be submitted again. Entries start as
`local`; files from earlier versions may say `pending`, read as `local`.
