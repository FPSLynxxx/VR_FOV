---
title: "VR FOV"
---

VR FOV is a SteamVR (OpenVR) application that measures the field of view you actually
get in your headset, two ways:

- **Straight ahead** (normal FOV): keep looking at the center marker while the indicator
  moves out; you see it in your peripheral vision.
- **Angular** (gaze FOV): keep your head still and look at the indicator itself, so your
  eye turns toward the edge. This reaches further, as the eye gets closer to the lens edge.

The app starts with a menu in the headset: measure both ways (straight ahead, then
angular), measure straight ahead only, fast measure (off, cardinal + diagonal, or cardinal
only), set the background (white,
gray, dark gray or black), submit a saved entry to the database, reset settings, open the
webpage, or exit. Move the flashing bar out until it disappears, then back in until you
just see it, and confirm: the value is the last angle you still see, so it never overstates
the field. Each method covers 16 directions (fast measure: 8, up, down, left, right and the
diagonals, or just those 4) for the left eye, then the right eye: left straight ahead, right straight
ahead, left angular, right angular. The both-eyes field is computed from the two. Each eye
starts with its instructions; only that eye sees the flashing bar, both see the center
marker. The short bars around the center show which directions are done. Nothing is saved
until the whole session is finished; Backspace steps back a point, even into the previous eye.

The app is keyboard only; its desktop window needs focus.

| Action           | Key                        |
| ---------------- | -------------------------- |
| Choose / select  | Up / Down, Enter           |
| Change setting   | Left / Right (in the menu) |
| Move indicator   | Up / Down (Shift: 5°)      |
| Confirm point    | Enter / Space              |
| Previous point   | Backspace / Delete         |
| Back to menu     | Escape                     |

The headset model and IPD come from SteamVR. Each headset gets its own results file next
to the executable, `VR_FOV_<model>.json` (e.g. `VR_FOV_Oculus_Quest2.json`); open one or
more below to view them. The FOV toggle switches between straight-ahead and angular
sessions, jumping to the other half of the same run. Show them as the combined (both eyes) field, per eye side by side, or both
eyes overlaid on one sphere (areas only one eye sees tinted, the area both see in green), with
stereo overlap, sphere coverage, and an optional overlay of the headset's theoretical
maximum FOV (its render frustum from SteamVR). Each session can carry a note of up to 100
characters, and the headset can be renamed when SteamVR reports the wrong model; saving
downloads the updated file to put back next to the executable.
Eye relief, IPD, headset position, facial interface and driver FOV settings all change
the result, so it describes your setup at the time of measuring.
