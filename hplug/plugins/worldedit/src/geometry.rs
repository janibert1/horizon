use serde::{Deserialize, Serialize};
pub type Pos = [i32; 3];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Region {
    Cuboid {
        min: Pos,
        max: Pos,
    },
    Polygon {
        points: Vec<[i32; 2]>,
        min_y: i32,
        max_y: i32,
    },
    Ellipsoid {
        center: Pos,
        radius: [f64; 3],
    },
    Cylinder {
        center: [i32; 2],
        radius: [f64; 2],
        min_y: i32,
        max_y: i32,
    },
    Global,
}
impl Region {
    pub fn cuboid(a: Pos, b: Pos) -> Self {
        Self::Cuboid {
            min: std::array::from_fn(|i| a[i].min(b[i])),
            max: std::array::from_fn(|i| a[i].max(b[i])),
        }
    }
    pub fn bounds(&self) -> (Pos, Pos) {
        match self {
            Self::Cuboid { min, max } => (*min, *max),
            Self::Polygon {
                points,
                min_y,
                max_y,
            } => (
                [
                    points.iter().map(|p| p[0]).min().unwrap_or(0),
                    *min_y,
                    points.iter().map(|p| p[1]).min().unwrap_or(0),
                ],
                [
                    points.iter().map(|p| p[0]).max().unwrap_or(0),
                    *max_y,
                    points.iter().map(|p| p[1]).max().unwrap_or(0),
                ],
            ),
            Self::Ellipsoid { center, radius } => (
                std::array::from_fn(|i| center[i].saturating_sub(radius[i].ceil() as i32)),
                std::array::from_fn(|i| center[i].saturating_add(radius[i].ceil() as i32)),
            ),
            Self::Cylinder {
                center,
                radius,
                min_y,
                max_y,
            } => (
                [
                    center[0].saturating_sub(radius[0].ceil() as i32),
                    *min_y,
                    center[1].saturating_sub(radius[1].ceil() as i32),
                ],
                [
                    center[0].saturating_add(radius[0].ceil() as i32),
                    *max_y,
                    center[1].saturating_add(radius[1].ceil() as i32),
                ],
            ),
            Self::Global => ([i32::MIN; 3], [i32::MAX; 3]),
        }
    }
    pub fn contains(&self, p: Pos) -> bool {
        if matches!(self, Self::Global) {
            return true;
        }
        let (lo, hi) = self.bounds();
        if (0..3).any(|i| p[i] < lo[i] || p[i] > hi[i]) {
            return false;
        }
        match self {
            Self::Cuboid { .. } => true,
            Self::Ellipsoid { center, radius } => {
                (0..3)
                    .map(|i| {
                        ((f64::from(p[i]) - f64::from(center[i])) / radius[i].max(0.5)).powi(2)
                    })
                    .sum::<f64>()
                    <= 1.0 + 1e-9
            }
            Self::Cylinder { center, radius, .. } => {
                ((f64::from(p[0]) - f64::from(center[0])) / radius[0].max(0.5)).powi(2)
                    + ((f64::from(p[2]) - f64::from(center[1])) / radius[1].max(0.5)).powi(2)
                    <= 1.0 + 1e-9
            }
            Self::Polygon { points, .. } => polygon_contains(points, [p[0], p[2]]),
            Self::Global => true,
        }
    }
    pub fn bounding_volume(&self) -> Option<u64> {
        let (lo, hi) = self.bounds();
        (0..3).try_fold(1u64, |v, i| {
            v.checked_mul((i64::from(hi[i]) - i64::from(lo[i]) + 1).try_into().ok()?)
        })
    }
    pub fn translate(&mut self, delta: Pos) -> Result<(), String> {
        let (lo, hi) = self.bounds();
        for i in 0..3 {
            lo[i].checked_add(delta[i]).ok_or("Coordinate overflow")?;
            hi[i].checked_add(delta[i]).ok_or("Coordinate overflow")?;
        }
        match self {
            Self::Cuboid { min, max } => {
                for i in 0..3 {
                    min[i] += delta[i];
                    max[i] += delta[i];
                }
            }
            Self::Polygon {
                points,
                min_y,
                max_y,
            } => {
                for p in points {
                    p[0] += delta[0];
                    p[1] += delta[2];
                }
                *min_y += delta[1];
                *max_y += delta[1];
            }
            Self::Cylinder {
                center,
                min_y,
                max_y,
                ..
            } => {
                center[0] += delta[0];
                center[1] += delta[2];
                *min_y += delta[1];
                *max_y += delta[1];
            }
            Self::Ellipsoid { center, .. } => {
                for i in 0..3 {
                    center[i] += delta[i];
                }
            }
            Self::Global => return Err("Global region cannot be moved".into()),
        }
        Ok(())
    }
}
fn polygon_contains(points: &[[i32; 2]], p: [i32; 2]) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut a = points[points.len() - 1];
    for &b in points {
        let (ax, az, bx, bz, px, pz) = (
            f64::from(a[0]),
            f64::from(a[1]),
            f64::from(b[0]),
            f64::from(b[1]),
            f64::from(p[0]),
            f64::from(p[1]),
        );
        if ((bx - ax) * (pz - az) - (bz - az) * (px - ax)).abs() < 1e-8
            && px >= ax.min(bx)
            && px <= ax.max(bx)
            && pz >= az.min(bz)
            && pz <= az.max(bz)
        {
            return true;
        }
        if (az > pz) != (bz > pz) && px < (bx - ax) * (pz - az) / (bz - az) + ax {
            inside = !inside;
        }
        a = b;
    }
    inside
}

/// Constant-memory chunk-major scan. A tick advances at most its configured scan count,
/// including rejected mask/shape positions, so huge sparse selections do not stall.
#[derive(Clone, Debug)]
pub struct Scan {
    lo: Pos,
    hi: Pos,
    chunk: [i32; 2],
    p: Pos,
    done: bool,
}
impl Scan {
    pub fn new(region: &Region) -> Self {
        let (lo, hi) = region.bounds();
        Self {
            lo,
            hi,
            chunk: [lo[0] >> 4, lo[2] >> 4],
            p: lo,
            done: false,
        }
    }
}
impl Iterator for Scan {
    type Item = Pos;
    fn next(&mut self) -> Option<Pos> {
        if self.done {
            return None;
        }
        let out = self.p;
        let x_end = self.hi[0].min(self.chunk[0].saturating_mul(16).saturating_add(15));
        let z_end = self.hi[2].min(self.chunk[1].saturating_mul(16).saturating_add(15));
        if self.p[1] < self.hi[1] {
            self.p[1] += 1;
        } else if self.p[0] < x_end {
            self.p[0] += 1;
            self.p[1] = self.lo[1];
        } else if self.p[2] < z_end {
            self.p[2] += 1;
            self.p[0] = self.lo[0].max(self.chunk[0] * 16);
            self.p[1] = self.lo[1];
        } else {
            if self.chunk[0] < self.hi[0] >> 4 {
                self.chunk[0] += 1;
            } else if self.chunk[1] < self.hi[2] >> 4 {
                self.chunk[1] += 1;
                self.chunk[0] = self.lo[0] >> 4;
            } else {
                self.done = true;
                return Some(out);
            }
            self.p = [
                self.lo[0].max(self.chunk[0] * 16),
                self.lo[1],
                self.lo[2].max(self.chunk[1] * 16),
            ];
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunk_scan_and_polygon_boundary() {
        let r = Region::cuboid([-17, -1, -2], [17, 1, 2]);
        let v: std::collections::HashSet<_> = Scan::new(&r).collect();
        assert_eq!(v.len(), 525);
        assert!(v.contains(&[-17, -1, -2]));
        assert!(v.contains(&[17, 1, 2]));
        let p = Region::Polygon {
            points: vec![[0, 0], [10, 0], [0, 10]],
            min_y: -64,
            max_y: 320,
        };
        assert!(p.contains([3, 20, 7]));
        assert!(!p.contains([7, 20, 7]));
        assert!(!p.contains([1, 321, 1]));
    }
}
