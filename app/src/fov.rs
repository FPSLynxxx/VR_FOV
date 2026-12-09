//! Measurement layout and the WIMFOV result payload (https://boll.itch.io/wimfov, "Log File").

use serde::{Deserialize, Serialize};

pub const POINT_COUNT: usize = 16;

/// Direction of each value index in degrees, clockwise from straight up, in WIMFOV order:
/// 0-3 cardinals (up, left, down, right), 4-7 diagonals, 8-15 the points in between.
pub const AZIMUTHS: [f32; POINT_COUNT] = [
    0.0, 270.0, 180.0, 90.0, //
    315.0, 225.0, 135.0, 45.0, //
    337.5, 292.5, 247.5, 202.5, 157.5, 112.5, 67.5, 22.5,
];

/// Value indices of the horizontal center line.
const LEFT: usize = 1;
const RIGHT: usize = 3;

/// OpenVR has no FoV zoom factor; Unity's default of 1.0, reported at 1000x like WIMFOV.
pub const ZOOM: i32 = 1000;

/// Which eyes saw the indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Eyes {
    Left,
    Right,
    Both,
}

/// Measured eyes, in order, for each method. `Both` is not measured: see `combine`.
pub const PHASES: [Eyes; 2] = [Eyes::Left, Eyes::Right];

/// Both-eyes values: per direction, the larger of the two eyes, i.e. what either eye sees.
pub fn combine(left: &[u32; POINT_COUNT], right: &[u32; POINT_COUNT]) -> [u32; POINT_COUNT] {
    std::array::from_fn(|i| left[i].max(right[i]))
}

/// Where the eye looks while the indicator moves; one method per session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gaze {
    /// At the center marker: the field seen looking straight ahead (normal FOV). Payloads
    /// without `gaze` predate the field and were measured this way.
    #[default]
    Fixed,
    /// At the indicator, the eye turning toward the edge: angular (gaze) FOV.
    Follow,
}

impl Gaze {
    pub fn title(self) -> &'static str {
        match self {
            Gaze::Fixed => "Straight-ahead FOV",
            Gaze::Follow => "Angular FOV",
        }
    }

    /// What to do during this method, as lines for the introduction screen.
    pub fn instructions(self) -> [&'static str; 2] {
        match self {
            Gaze::Fixed => [
                "Keep looking at the center dot the whole time.",
                "Watch the flashing bar from the corner of your eye.",
            ],
            Gaze::Follow => [
                "Keep your head still and look as far out as you can,",
                "following the lens edge with your eyes as the bar moves.",
            ],
        }
    }
}

/// WIMFOV payload plus `eye`, `gaze` and `points`, so per-eye entries, methods and fast
/// measurements stay distinguishable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    /// Comma-separated whole-degree angles in `AZIMUTHS` order.
    pub values: String,
    /// `Prop_ModelNumber_String` of the HMD.
    pub model: String,
    /// The XR platform, as Unity reports it for SteamVR.
    pub family: String,
    /// Distance between the eye positions in units of 10 micrometers (63 mm = 6300).
    pub ipd: i32,
    /// FoV zoom factor x1000.
    pub zoom: i32,
    pub eye: Eyes,
    #[serde(default)]
    pub gaze: Gaze,
    /// Points actually measured: 16, or 8 / 4 with fast measure (`PointSet`), the others
    /// estimated by `fill_unmeasured`.
    #[serde(default = "all_points")]
    pub points: u32,
}

fn all_points() -> u32 {
    POINT_COUNT as u32
}

impl Payload {
    pub fn new(
        values: &[u32; POINT_COUNT],
        model: &str,
        ipd_meters: f32,
        eye: Eyes,
        gaze: Gaze,
        points: u32,
    ) -> Self {
        Payload {
            values: values.map(|v| v.to_string()).join(","),
            model: model.to_owned(),
            family: "OpenVR".to_owned(),
            ipd: (ipd_meters * 100_000.0).round() as i32,
            zoom: ZOOM,
            eye,
            gaze,
            points,
        }
    }
}

/// Horizontal field seen by both eyes, from the per-eye center horizontal values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StereoOverlap {
    /// Width of the overlap in degrees.
    pub degrees: u32,
    /// Overlap as a share of the horizontal field seen by either eye, one decimal.
    pub percent: f64,
}

impl StereoOverlap {
    /// Each eye covers [-left, +right] around straight ahead; the overlap is the intersection
    /// of the two spans, the total their union.
    pub fn new(left_eye: &[u32; POINT_COUNT], right_eye: &[u32; POINT_COUNT]) -> Self {
        let (l, r) = (left_eye, right_eye);
        let degrees = l[LEFT].min(r[LEFT]) + l[RIGHT].min(r[RIGHT]);
        let total = l[LEFT].max(r[LEFT]) + l[RIGHT].max(r[RIGHT]);
        let percent = if total == 0 {
            0.0
        } else {
            (degrees as f64 * 1000.0 / total as f64).round() / 10.0
        };
        StereoOverlap { degrees, percent }
    }
}

/// One value per measured `Eyes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerEye<T> {
    pub left: T,
    pub right: T,
    pub both: T,
}

/// Rounds to one decimal.
pub fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The measured outline as (azimuth°, angle from straight ahead°), sorted by azimuth.
pub fn outline(values: &[u32; POINT_COUNT]) -> Vec<(f64, f64)> {
    let mut points: Vec<(f64, f64)> = AZIMUTHS
        .iter()
        .zip(values)
        .map(|(&a, &v)| (a as f64, v as f64))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points
}

/// Percent of the full sphere inside a closed outline of (azimuth°, angle°) points sorted by
/// azimuth, one decimal. The angle is interpolated linearly in azimuth between points; the
/// solid angle is the integral of (1 - cos angle) over azimuth, out of 4π.
pub fn sphere_coverage(outline: &[(f64, f64)]) -> f64 {
    const SUBSTEPS: usize = 64;
    let mut solid = 0.0;
    for (i, &(a0, t0)) in outline.iter().enumerate() {
        let (a1, t1) = outline[(i + 1) % outline.len()];
        let span = (a1 - a0).rem_euclid(360.0).to_radians() / SUBSTEPS as f64;
        for k in 0..SUBSTEPS {
            let f = (k as f64 + 0.5) / SUBSTEPS as f64;
            solid += (1.0 - (t0 + (t1 - t0) * f).to_radians().cos()) * span;
        }
    }
    round1(solid / (4.0 * std::f64::consts::PI) * 100.0)
}

/// Which points a session measures; the fast sets estimate the rest with `fill_unmeasured`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PointSet {
    #[default]
    All,
    /// Up, down, left, right and the four diagonals: indices 0-7.
    CardinalDiagonal,
    /// Up, down, left, right: indices 0-3.
    Cardinal,
}

impl PointSet {
    const ALL: [PointSet; 3] = [
        PointSet::All,
        PointSet::CardinalDiagonal,
        PointSet::Cardinal,
    ];

    /// Points measured: the first `count` indices in WIMFOV order.
    pub fn count(self) -> usize {
        match self {
            PointSet::All => POINT_COUNT,
            PointSet::CardinalDiagonal => 8,
            PointSet::Cardinal => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PointSet::All => "Off (16 points)",
            PointSet::CardinalDiagonal => "Cardinal + diagonal (8)",
            PointSet::Cardinal => "Cardinal only (4)",
        }
    }

    /// Next (or previous, for a negative step) set, wrapping around.
    pub fn cycled(self, step: i32) -> Self {
        let i = Self::ALL.iter().position(|&p| p == self).unwrap_or(0) as i32;
        Self::ALL[(i + step).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// Estimates the points a fast measure skipped, from the first `measured` (4 or 8) values:
/// first the diagonals (4-7) from the cardinals 45° either side, then the points in between
/// (8-15) from their neighbours 22.5° either side. Each is the rounded-up mean of the two.
pub fn fill_unmeasured(values: &mut [u32; POINT_COUNT], measured: usize) {
    let mut fill = |range: std::ops::Range<usize>, offset: f32| {
        let known = range.start;
        let at = |azimuth: f32| {
            AZIMUTHS[..known]
                .iter()
                .position(|&a| a == azimuth.rem_euclid(360.0))
        };
        for i in range {
            let (Some(a), Some(b)) = (at(AZIMUTHS[i] - offset), at(AZIMUTHS[i] + offset)) else {
                unreachable!("every estimated point has measured neighbours");
            };
            values[i] = (values[a] + values[b]).div_ceil(2);
        }
    };
    if measured <= 4 {
        fill(4..8, 45.0);
    }
    if measured <= 8 {
        fill(8..POINT_COUNT, 22.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sphere_coverage_of_constant_outlines() {
        assert_eq!(sphere_coverage(&outline(&[90; POINT_COUNT])), 50.0);
        assert_eq!(sphere_coverage(&outline(&[180; POINT_COUNT])), 100.0);
        // Cap of half-angle 60°: (1 - cos 60°) / 2 = 25%.
        assert_eq!(sphere_coverage(&outline(&[60; POINT_COUNT])), 25.0);
    }

    #[test]
    fn stereo_overlap_is_shared_horizontal_span() {
        let mut left = [40; POINT_COUNT];
        let mut right = [40; POINT_COUNT];
        // Left eye: 55 temporal (left), 47 nasal (right); right eye mirrored.
        (left[LEFT], left[RIGHT]) = (55, 47);
        (right[LEFT], right[RIGHT]) = (47, 53);
        // Shared span 47 + 47 of total 55 + 53.
        assert_eq!(
            StereoOverlap::new(&left, &right),
            StereoOverlap {
                degrees: 94,
                percent: 87.0
            }
        );
    }

    #[test]
    fn payload_matches_wimfov_shape() {
        let values = [
            50, 48, 56, 47, 51, 52, 53, 49, 40, 41, 42, 43, 44, 45, 46, 39,
        ];
        let payload = Payload::new(&values, "Index", 0.06312, Eyes::Left, Gaze::Follow, 16);
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "values": "50,48,56,47,51,52,53,49,40,41,42,43,44,45,46,39",
                "model": "Index",
                "family": "OpenVR",
                "ipd": 6312,
                "zoom": 1000,
                "eye": "left",
                "gaze": "follow",
                "points": 16,
            })
        );
    }
}
