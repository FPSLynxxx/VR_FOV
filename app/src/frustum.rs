//! Theoretical maximum FOV: the area each eye's render frustum covers, from SteamVR's raw
//! projection and eye-to-head transform. The hidden-area mask is not applied.

use serde::{Deserialize, Serialize};

use crate::fov::round1;
use crate::openvr::Matrix34;

/// Azimuth spacing of the stored outlines, starting straight up and going clockwise.
pub const STEP_DEGREES: f64 = 5.0;

/// Largest angle from straight ahead each eye's frustum reaches, per azimuth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TheoreticalMax {
    pub step_degrees: f64,
    pub left: Vec<f64>,
    pub right: Vec<f64>,
    /// Either eye: the larger of the two per azimuth.
    pub both: Vec<f64>,
}

pub struct Frustum {
    /// Tangent bounds: x from left to right, y from low to high.
    x: (f64, f64),
    y: (f64, f64),
    /// Eye-to-head rotation, row-major.
    rotation: [[f64; 3]; 3],
}

impl Frustum {
    /// `tan` as from `GetProjectionRaw`: left, right, top, bottom.
    pub fn new(tan: [f32; 4], eye_to_head: &Matrix34) -> Self {
        let [l, r, t, b] = tan.map(f64::from);
        let m = &eye_to_head.m;
        Frustum {
            x: (l.min(r), l.max(r)),
            y: (t.min(b), t.max(b)),
            rotation: [0, 1, 2].map(|row| [0, 1, 2].map(|col| m[row][col] as f64)),
        }
    }

    /// Whether the head-space direction at `angle` from straight ahead, toward `azimuth`
    /// (clockwise from up), is inside the frustum.
    fn contains(&self, angle: f64, azimuth: f64) -> bool {
        let (t, a) = (angle.to_radians(), azimuth.to_radians());
        let d = [t.sin() * a.sin(), t.sin() * a.cos(), -t.cos()];
        // Head to eye is the transposed rotation.
        let e = [0, 1, 2].map(|col| {
            (0..3)
                .map(|row| self.rotation[row][col] * d[row])
                .sum::<f64>()
        });
        if e[2] >= 0.0 {
            return false;
        }
        let (x, y) = (e[0] / -e[2], e[1] / -e[2]);
        (self.x.0..=self.x.1).contains(&x) && (self.y.0..=self.y.1).contains(&y)
    }

    /// Largest angle from straight ahead still inside the frustum toward `azimuth`, 0.1°.
    pub fn max_angle(&self, azimuth: f64) -> f64 {
        if !self.contains(0.0, azimuth) {
            return 0.0;
        }
        let mut inside = 0.0;
        while inside < 179.0 && self.contains(inside + 1.0, azimuth) {
            inside += 1.0;
        }
        let mut outside = inside + 1.0;
        for _ in 0..16 {
            let mid = (inside + outside) / 2.0;
            if self.contains(mid, azimuth) {
                inside = mid;
            } else {
                outside = mid;
            }
        }
        round1(inside)
    }
}

pub fn theoretical_max(left: &Frustum, right: &Frustum) -> TheoreticalMax {
    let steps = (360.0 / STEP_DEGREES) as usize;
    let azimuths = (0..steps).map(|i| i as f64 * STEP_DEGREES);
    let left: Vec<f64> = azimuths.clone().map(|a| left.max_angle(a)).collect();
    let right: Vec<f64> = azimuths.map(|a| right.max_angle(a)).collect();
    let both = left.iter().zip(&right).map(|(l, r)| l.max(*r)).collect();
    TheoreticalMax {
        step_degrees: STEP_DEGREES,
        left,
        right,
        both,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Matrix34 {
        Matrix34 {
            m: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        }
    }

    #[test]
    fn square_frustum_reaches_corners_further() {
        let f = Frustum::new([-1.0, 1.0, -1.0, 1.0], &identity());
        assert_eq!(f.max_angle(0.0), 45.0);
        assert_eq!(f.max_angle(90.0), 45.0);
        // Corner direction: atan(sqrt 2).
        assert_eq!(f.max_angle(45.0), 54.7);
    }

    #[test]
    fn canted_eye_shifts_its_field_outward() {
        // Left eye turned 10° to the left: rotation about +y by +10°.
        let (s, c) = 10f32.to_radians().sin_cos();
        let cant = Matrix34 {
            m: [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]],
        };
        let f = Frustum::new([-1.0, 1.0, -1.0, 1.0], &cant);
        assert_eq!(f.max_angle(270.0), 55.0);
        assert_eq!(f.max_angle(90.0), 35.0);
    }
}
