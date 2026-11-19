//! Reach and hitbox: attacks from farther than the weapon reaches, or aimed beside the target.
//!
//! Vanilla's server only drops an attack whose target is farther than the attack range plus 3 blocks
//! (`handleAttack`: `isWithinAttackRange(item, box, 3.0)`, slack for lag), so a client that reaches 4 to 6
//! blocks is not stopped by it. The rules here compare the same eye-to-box distance with the range
//! without that slack (plus a tolerance for the target's and the player's own movement between what the
//! client saw and what the server has), and check that the look direction passes through the target's
//! box (the client picks its target along the view ray: `GameRenderer.pick`, a box grown by the
//! entity's pick radius, 0 for most). They are written from vanilla's rules and from what such cheats
//! do, with no game state.

/// The eye's distance to a box, 0 inside it (`Aabb.distanceToSqr(Vec3).sqrt()`).
pub fn eye_distance(eye: [f64; 3], min: [f64; 3], max: [f64; 3]) -> f64 {
    (0..3)
        .map(|a| (eye[a] - eye[a].clamp(min[a], max[a])).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// `Entity.calculateViewVector(xRot, yRot)`: the unit vector a yaw and pitch (degrees) look along.
pub fn look(yaw: f32, pitch: f32) -> [f64; 3] {
    let pitch = f64::from(pitch).to_radians();
    let yaw = -f64::from(yaw).to_radians();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    [sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch]
}

/// Whether the ray from `eye` along `dir` (t from 0 up) passes through the box grown by `grow` on
/// every side (the slab test).
pub fn ray_hits(eye: [f64; 3], dir: [f64; 3], min: [f64; 3], max: [f64; 3], grow: f64) -> bool {
    let (mut near, mut far) = (0.0_f64, f64::INFINITY);
    for a in 0..3 {
        let (lo, hi) = (min[a] - grow, max[a] + grow);
        if dir[a].abs() < 1.0E-12 {
            if eye[a] < lo || eye[a] > hi {
                return false;
            }
            continue;
        }
        let (t0, t1) = ((lo - eye[a]) / dir[a], (hi - eye[a]) / dir[a]);
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
        if near > far {
            return false;
        }
    }
    true
}

/// The angle, in degrees, between `dir` and the direction from the eye to the nearest point of the box.
pub fn off_angle(eye: [f64; 3], dir: [f64; 3], min: [f64; 3], max: [f64; 3]) -> f64 {
    let to: [f64; 3] = std::array::from_fn(|a| eye[a].clamp(min[a], max[a]) - eye[a]);
    let length = to.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length < 1.0E-9 {
        return 0.0;
    }
    let dot = (0..3).map(|a| to[a] * dir[a]).sum::<f64>() / length;
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

/// What an attack broke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Foul {
    /// The target's box was `distance` from the eye, beyond the weapon's `allowed` reach.
    Reach { distance: f64, allowed: f64 },
    /// The look direction missed the target's box (grown by the margin) by this many degrees.
    Hitbox { off_degrees: f64 },
}

/// Judge one attack. `allowed` is the weapon's reach (the attribute, or the item's attack range) and
/// `reach_margin` what is added for movement the server hasn't seen; `hitbox_margin` grows the box the
/// view ray must cross. `slack` is how far the target and the player may have moved since the client's
/// last picture of them (blocks): it grows both margins.
pub fn judge(blow: &Blow, limits: &Limits) -> Option<Foul> {
    let Blow {
        eye,
        yaw,
        pitch,
        min,
        max,
    } = *blow;
    let distance = eye_distance(eye, min, max);
    if distance > limits.allowed + limits.reach_margin + limits.slack {
        return Some(Foul::Reach {
            distance,
            allowed: limits.allowed,
        });
    }
    let dir = look(yaw, pitch);
    if !ray_hits(eye, dir, min, max, limits.hitbox_margin + limits.slack) {
        return Some(Foul::Hitbox {
            off_degrees: off_angle(eye, dir, min, max),
        });
    }
    None
}

/// An attack as the server has it: the eye, the look (degrees) and the target's box.
#[derive(Clone, Copy, Debug)]
pub struct Blow {
    pub eye: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// What an attack may be, in blocks: the weapon's reach, what is added for movement the server
/// hasn't seen, the margin the view ray's box is grown by, and the slack both margins share (how far
/// the target and the player may have moved since the client's last picture of them).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub allowed: f64,
    pub reach_margin: f64,
    pub hitbox_margin: f64,
    pub slack: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    // A zombie-sized box 2.9 blocks south (+z) of the eye, at the same height.
    const MIN: [f64; 3] = [-0.3, 0.0, 2.9];
    const MAX: [f64; 3] = [0.3, 1.95, 3.5];
    const EYE: [f64; 3] = [0.0, 1.62, 0.0];

    fn blow(yaw: f32, pitch: f32, min: [f64; 3], max: [f64; 3]) -> Blow {
        Blow {
            eye: EYE,
            yaw,
            pitch,
            min,
            max,
        }
    }

    fn limits(allowed: f64, slack: f64) -> Limits {
        Limits {
            allowed,
            reach_margin: 0.5,
            hitbox_margin: 0.3,
            slack,
        }
    }

    #[test]
    fn yaw_zero_looks_south_and_pitch_down_looks_down() {
        let d = look(0.0, 0.0);
        assert!((d[2] - 1.0).abs() < 1e-9 && d[0].abs() < 1e-9 && d[1].abs() < 1e-9);
        let d = look(90.0, 0.0);
        assert!((d[0] + 1.0).abs() < 1e-9, "{d:?}");
        let d = look(0.0, 90.0);
        assert!((d[1] + 1.0).abs() < 1e-9, "{d:?}");
    }

    #[test]
    fn a_blow_in_reach_aimed_at_the_target_is_clean() {
        assert_eq!(judge(&blow(0.0, 0.0, MIN, MAX), &limits(3.0, 0.0)), None);
        // Aimed at the target's near edge, a quarter block off its middle.
        let yaw = -(0.25_f64.atan2(2.9)).to_degrees() as f32;
        assert_eq!(judge(&blow(yaw, 0.0, MIN, MAX), &limits(3.0, 0.0)), None);
    }

    #[test]
    fn reaching_past_the_weapon_is_caught() {
        let (far_min, far_max) = ([-0.3, 0.0, 4.2], [0.3, 1.95, 4.8]);
        match judge(&blow(0.0, 0.0, far_min, far_max), &limits(3.0, 0.0)) {
            Some(Foul::Reach { distance, allowed }) => {
                assert!((distance - 4.2).abs() < 1e-9);
                assert_eq!(allowed, 3.0);
            }
            other => panic!("{other:?}"),
        }
        // The margin and the slack forgive a little.
        let near = blow(0.0, 0.0, [-0.3, 0.0, 3.4], MAX);
        assert_eq!(judge(&near, &limits(3.0, 0.0)), None);
        assert_eq!(
            judge(&blow(0.0, 0.0, far_min, far_max), &limits(3.0, 1.0)),
            None
        );
        // A longer weapon (a spear) reaches farther.
        assert_eq!(
            judge(&blow(0.0, 0.0, far_min, far_max), &limits(4.5, 0.0)),
            None
        );
    }

    #[test]
    fn aiming_beside_the_target_is_a_hitbox_foul() {
        // Looking 30 degrees to the side of a target 3 blocks away.
        match judge(&blow(30.0, 0.0, MIN, MAX), &limits(3.0, 0.0)) {
            Some(Foul::Hitbox { off_degrees }) => assert!(off_degrees > 20.0, "{off_degrees}"),
            other => panic!("{other:?}"),
        }
        // Looking at the ceiling.
        assert!(matches!(
            judge(&blow(0.0, -80.0, MIN, MAX), &limits(3.0, 0.0)),
            Some(Foul::Hitbox { .. })
        ));
    }

    #[test]
    fn standing_inside_the_box_is_never_a_foul() {
        let inside = Blow {
            eye: [0.0, 1.0, 3.0],
            yaw: 123.0,
            pitch: 45.0,
            min: MIN,
            max: MAX,
        };
        let tight = Limits {
            hitbox_margin: 0.0,
            ..limits(3.0, 0.0)
        };
        assert_eq!(judge(&inside, &tight), None);
    }
}
