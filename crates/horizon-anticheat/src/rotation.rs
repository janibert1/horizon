//! Rotation checks: `badpackets` (a rotation vanilla's client cannot send) and `aim` (a rotation no
//! mouse makes).
//!
//! Vanilla's client keeps its pitch in -90..90 (`Entity.setXRot` clamps it) and turns by whole mouse
//! steps: `Entity.turn` adds `0.15 * delta * (0.6 * sensitivity + 0.2)^3 * 8` to its pitch, with the
//! mouse's `delta` a number of pixels, so every pitch change of one client is a multiple of one step
//! (0.0096 degrees at sensitivity 0, 0.614 at 100 %). A rotation changed by amounts with no common step
//! larger than that is not a mouse's: an aim bot's. A controller or a touch screen turns smoothly, so
//! the aim rule only logs until real players have shown what it does with them.

/// The pitch, in degrees, a client's pitch never leaves, with the precision of a float.
pub const MAX_PITCH: f32 = 90.0;

/// What is wrong with a rotation as it came.
pub fn invalid(yaw: f32, pitch: f32) -> Option<&'static str> {
    if !yaw.is_finite() || !pitch.is_finite() {
        Some("a rotation that is not a number")
    } else if pitch.abs() > MAX_PITCH + 1.0E-3 {
        Some("a pitch beyond 90 degrees")
    } else {
        None
    }
}

/// The smallest step of any mouse (sensitivity 0), in degrees, less the float error of two rotations.
pub const SMALLEST_STEP: f64 = 0.0096 * 0.9;

/// How many pitch changes the aim rule weighs together.
const SAMPLES: usize = 24;

/// The largest pitch change a tick may make and still be one mouse movement judged here (bigger flicks
/// are skipped: they cross many steps and the float error counts for more).
const MAX_DELTA: f64 = 25.0;

/// The pitch changes of one client.
#[derive(Clone, Debug, Default)]
pub struct Aim {
    last: Option<f32>,
    deltas: Vec<f64>,
}

impl Aim {
    /// Forget the rotation (a teleport, a vehicle, a respawn turn the player without the mouse).
    pub fn reset(&mut self) {
        self.last = None;
        self.deltas.clear();
    }

    /// The client's pitch after a move packet. Some(the common step found, in degrees) when the last
    /// [`SAMPLES`] changes have no step a mouse could make.
    pub fn pitch(&mut self, pitch: f32) -> Option<f64> {
        let last = self.last.replace(pitch)?;
        // At the end of the range the clamp, not the mouse, ends the change.
        if pitch.abs() >= MAX_PITCH - 1.0E-3 || last.abs() >= MAX_PITCH - 1.0E-3 {
            return None;
        }
        let delta = f64::from(pitch - last).abs();
        if delta < 1.0E-6 || delta > MAX_DELTA {
            return None;
        }
        self.deltas.push(delta);
        if self.deltas.len() < SAMPLES {
            return None;
        }
        let fits = fits_a_mouse(&self.deltas);
        let smallest = self.deltas.iter().copied().fold(f64::INFINITY, f64::min);
        self.deltas.clear();
        (!fits).then_some(smallest)
    }
}

/// Whether `deltas` are all whole multiples, within the float error of two rotations, of one step no
/// smaller than any mouse's. The smallest change is a whole number `m` of steps itself, so the
/// candidates are its `m`th parts (from the whole down to [`SMALLEST_STEP`]).
pub fn fits_a_mouse(deltas: &[f64]) -> bool {
    /// A rotation is a float: two of them differ by this much from the exact change.
    const ERROR: f64 = 4.0E-4;
    let smallest = deltas.iter().copied().fold(f64::INFINITY, f64::min);
    if !smallest.is_finite() {
        return true;
    }
    (1..)
        .map(|m| smallest / f64::from(m))
        .take_while(|&step| step >= SMALLEST_STEP)
        .any(|step| {
            deltas
                .iter()
                .all(|&d| (d - (d / step).round() * step).abs() < ERROR)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed pitches made of `counts` mouse pixels of `step` degrees each, as a float32 client does.
    fn feed(aim: &mut Aim, start: f32, step: f32, counts: &[i32]) -> Vec<f64> {
        let mut pitch = start;
        let mut found = Vec::new();
        for &c in counts {
            pitch = (pitch + c as f32 * step).clamp(-90.0, 90.0);
            if let Some(s) = aim.pitch(pitch) {
                found.push(s);
            }
        }
        found
    }

    /// A deterministic spread of mouse movements, 1 to 40 pixels either way.
    fn mouse(n: usize) -> Vec<i32> {
        let mut x = 12345_u32;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let m = 1 + (x >> 24) as i32 % 40;
                if x & 0x100 == 0 { m } else { -m }
            })
            .collect()
    }

    #[test]
    fn a_mouse_at_any_sensitivity_has_a_step() {
        for sensitivity in [0.0_f64, 0.25, 0.5, 1.0] {
            let step = ((sensitivity * 0.6 + 0.2).powi(3) * 8.0 * 0.15) as f32;
            let found = feed(&mut Aim::default(), 10.0, step, &mouse(480));
            assert!(found.is_empty(), "sensitivity {sensitivity}: {found:?}");
        }
    }

    #[test]
    fn deltas_with_no_common_step_are_an_aim_bot() {
        // An aim bot's smooth correction: arbitrary fractions of a degree.
        let mut aim = Aim::default();
        let mut pitch = 0.0_f32;
        let mut flagged = false;
        for i in 0..80 {
            pitch += 0.137 + (i as f32 * 0.0731).sin() * 0.9;
            flagged |= aim.pitch(pitch).is_some();
        }
        assert!(flagged);
    }

    #[test]
    fn the_end_of_the_range_and_flicks_are_not_judged() {
        let mut aim = Aim::default();
        // Looking straight down and up again: clamped changes.
        for i in 0..100 {
            let pitch = if i % 2 == 0 { 90.0 } else { -90.0 };
            assert_eq!(aim.pitch(pitch), None);
        }
        // 60 degree flicks are skipped, never collected.
        let mut aim = Aim::default();
        for i in 0..100 {
            assert_eq!(aim.pitch(if i % 2 == 0 { 30.0 } else { -30.0 }), None);
        }
    }

    #[test]
    fn invalid_rotations_are_named() {
        assert_eq!(invalid(10.0, 45.0), None);
        assert_eq!(invalid(-720.5, -90.0), None);
        assert!(invalid(0.0, 90.5).is_some());
        assert!(invalid(0.0, -180.0).is_some());
        assert!(invalid(f32::INFINITY, 0.0).is_some());
        assert!(invalid(0.0, f32::NAN).is_some());
    }

    #[test]
    fn reset_forgets_the_last_pitch() {
        let mut aim = Aim::default();
        aim.pitch(10.0);
        aim.reset();
        // The first pitch after a reset is a starting point, not a change.
        assert_eq!(aim.pitch(40.0), None);
        assert!(aim.deltas.is_empty());
    }
}
