//! One measuring session: each method in `methods` runs the `fov::PHASES` (left eye, then
//! right eye), each over every point of `order`. Nothing is final until every method is done,
//! so undo can step back across phases and methods. Free of OpenVR and GL so the flow is
//! testable.

use crate::fov::{Eyes, Gaze, PHASES, POINT_COUNT, PointSet, fill_unmeasured};

/// Where the indicator starts for every point.
pub const START_ANGLE: u32 = 35;
pub const MAX_ANGLE: u32 = 179;

/// Every point, in WIMFOV index order; a `PointSet` measures a prefix of it.
const ORDER: [usize; POINT_COUNT] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Angles per measured eye, in `fov::PHASES` order.
pub type Values = [[u32; POINT_COUNT]; 2];

/// What a confirmed point completed.
#[derive(Debug, PartialEq)]
pub enum Confirmed {
    Point,
    /// An eye ended; the other eye of the same method starts.
    Phase,
    /// A method ended; the next method starts.
    Method,
    /// Every method is done: each method's values, unmeasured points estimated.
    Done(Vec<(Gaze, Values)>),
}

pub struct Session {
    methods: &'static [Gaze],
    order: &'static [usize],
    /// One entry per method.
    values: Vec<Values>,
    /// Points registered across the whole session.
    step: usize,
    pub angle: u32,
}

impl Session {
    pub fn new(methods: &'static [Gaze], set: PointSet) -> Self {
        assert!(!methods.is_empty());
        Session {
            methods,
            order: &ORDER[..set.count()],
            values: vec![[[0; POINT_COUNT]; PHASES.len()]; methods.len()],
            step: 0,
            angle: START_ANGLE,
        }
    }

    /// Points measured per eye: 16, or 8 / 4 with fast measure.
    pub fn points(&self) -> usize {
        self.order.len()
    }

    fn per_method(&self) -> usize {
        PHASES.len() * self.points()
    }

    fn method(&self) -> usize {
        self.step / self.per_method()
    }

    fn phase_index(&self) -> usize {
        self.step % self.per_method() / self.points()
    }

    pub fn gaze(&self) -> Gaze {
        self.methods[self.method()]
    }

    /// 1-based position of the current method, and how many there are.
    pub fn method_number(&self) -> (usize, usize) {
        (self.method() + 1, self.methods.len())
    }

    pub fn phase(&self) -> Eyes {
        PHASES[self.phase_index()]
    }

    /// Whether no point of the current method is registered yet.
    pub fn at_method_start(&self) -> bool {
        self.step.is_multiple_of(self.per_method())
    }

    /// Whether any point is registered, so there is a step to go back to.
    pub fn can_undo(&self) -> bool {
        self.step > 0
    }

    /// 0-based position within the current phase.
    pub fn position(&self) -> usize {
        self.step % self.points()
    }

    /// Index (WIMFOV order) of the point being measured.
    pub fn point(&self) -> usize {
        self.order[self.position()]
    }

    /// (index, angle) of the points already registered in the current phase.
    pub fn registered(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        let phase = &self.values[self.method()][self.phase_index()];
        self.order[..self.position()].iter().map(|&i| (i, phase[i]))
    }

    pub fn adjust(&mut self, delta: i32) {
        self.angle = self.angle.saturating_add_signed(delta).clamp(1, MAX_ANGLE);
    }

    /// Registers the current angle and moves to the next point.
    pub fn confirm(&mut self) -> Confirmed {
        let (method, phase, point) = (self.method(), self.phase_index(), self.point());
        self.values[method][phase][point] = self.angle;
        self.step += 1;
        self.angle = START_ANGLE;
        if self.step == self.methods.len() * self.per_method() {
            let points = self.points();
            let results = self
                .methods
                .iter()
                .zip(&self.values)
                .map(|(&gaze, values)| {
                    let mut values = *values;
                    for eye in &mut values {
                        fill_unmeasured(eye, points);
                    }
                    (gaze, values)
                })
                .collect();
            // Stay on the last point, so a stray key after the end stays in range.
            self.step -= 1;
            return Confirmed::Done(results);
        }
        if self.at_method_start() {
            Confirmed::Method
        } else if self.position() == 0 {
            Confirmed::Phase
        } else {
            Confirmed::Point
        }
    }

    /// Steps back one point, across eyes and methods, restoring its angle.
    pub fn undo(&mut self) {
        if self.step > 0 {
            self.step -= 1;
            self.angle = self.values[self.method()][self.phase_index()][self.point()];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_each_method_through_both_eyes_and_returns_all_at_the_end() {
        let mut s = Session::new(&[Gaze::Fixed, Gaze::Follow], PointSet::All);
        let mut events = Vec::new();
        let per_method = PHASES.len() * POINT_COUNT;
        let mut done = None;
        for i in 0..2 * per_method {
            assert_eq!(s.phase(), PHASES[(i % per_method) / POINT_COUNT]);
            s.adjust(i as i32 % 7);
            match s.confirm() {
                Confirmed::Point => {}
                Confirmed::Done(results) => done = Some(results),
                other => events.push(other),
            }
        }
        // Left straight-ahead, right straight-ahead, left angular, right angular.
        assert_eq!(
            events,
            [Confirmed::Phase, Confirmed::Method, Confirmed::Phase]
        );
        let done = done.unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].0, Gaze::Fixed);
        assert_eq!(done[1].0, Gaze::Follow);
        // Last point of the first method's right eye: i = 31 -> 35 + 31 % 7.
        assert_eq!(done[0].1[1][15], START_ANGLE + 31 % 7);
    }

    #[test]
    fn undo_crosses_eyes_and_methods() {
        let mut s = Session::new(&[Gaze::Fixed, Gaze::Follow], PointSet::Cardinal);
        for _ in 0..3 {
            s.confirm();
        }
        s.adjust(10);
        assert_eq!(s.confirm(), Confirmed::Phase);
        s.undo();
        assert_eq!((s.phase(), s.point(), s.angle), (Eyes::Left, 3, 45));
        for _ in 0..4 {
            s.confirm();
        }
        assert_eq!(s.confirm(), Confirmed::Method);
        assert_eq!(s.gaze(), Gaze::Follow);
        s.undo();
        assert_eq!(
            (s.gaze(), s.phase(), s.point()),
            (Gaze::Fixed, Eyes::Right, 3)
        );
    }

    #[test]
    fn fast_measures_eight_points_and_fills_the_rest() {
        let mut s = Session::new(&[Gaze::Fixed], PointSet::CardinalDiagonal);
        let mut result = None;
        for i in 0..2 * 8 {
            assert!(s.point() < 8);
            // Up 40, left 50, down 60, right 70, diagonals 45.
            s.adjust([5, 15, 25, 35, 10, 10, 10, 10][i % 8]);
            if let Confirmed::Done(results) = s.confirm() {
                result = Some(results[0].1);
            }
        }
        let left = result.unwrap()[0];
        assert_eq!(&left[..8], &[40, 50, 60, 70, 45, 45, 45, 45]);
        // 8 sits between up (40) and up-left (45): 42.5 rounds to 43.
        assert_eq!(left[8], 43);
        // 13 sits between down-right (45) and right (70): 57.5 -> 58.
        assert_eq!(left[13], 58);
    }

    #[test]
    fn cardinal_only_estimates_diagonals_then_the_rest() {
        let mut s = Session::new(&[Gaze::Fixed], PointSet::Cardinal);
        let mut result = None;
        for i in 0..2 * 4 {
            assert!(s.point() < 4);
            // Up 40, left 50, down 60, right 70.
            s.adjust([5, 15, 25, 35][i % 4]);
            if let Confirmed::Done(results) = s.confirm() {
                result = Some(results[0].1);
            }
        }
        let left = result.unwrap()[0];
        // Diagonals: up-left, down-left, down-right, up-right from their two cardinals.
        assert_eq!(&left[..8], &[40, 50, 60, 70, 45, 55, 65, 55]);
        // 8 sits between up (40) and the estimated up-left (45).
        assert_eq!(left[8], 43);
    }

    #[test]
    fn angle_stays_in_range() {
        let mut s = Session::new(&[Gaze::Fixed], PointSet::All);
        s.adjust(-100);
        assert_eq!(s.angle, 1);
        s.adjust(1000);
        assert_eq!(s.angle, MAX_ANGLE);
    }
}
