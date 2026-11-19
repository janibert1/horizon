//! Pure height filter; the adapter evaluates one bounded batch of columns per tick.
/// A separable 3x3 Gaussian kernel with nearest-edge extension. Calling this on
/// each column completes one pass; the next pass must read the preceding output.
pub fn gaussian_height(
    p: [i32; 2],
    lo: [i32; 2],
    hi: [i32; 2],
    height: impl Fn([i32; 2]) -> i32,
) -> i32 {
    let mut sum = 0i64;
    for (dx, wx) in [(-1, 1), (0, 2), (1, 1)] {
        for (dz, wz) in [(-1, 1), (0, 2), (1, 1)] {
            let q = [
                p[0].saturating_add(dx).clamp(lo[0], hi[0]),
                p[1].saturating_add(dz).clamp(lo[1], hi[1]),
            ];
            sum += i64::from(height(q)) * wx * wz;
        }
    }
    (sum as f64 / 16.0).round() as i32
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gaussian_repeated_passes_and_edges() {
        let first = |p| gaussian_height(p, [0, 0], [4, 4], |q| if q == [2, 2] { 64 } else { 0 });
        assert_eq!(first([2, 2]), 16);
        assert_eq!(first([1, 2]), 8);
        assert_eq!(first([0, 0]), 0);
        assert_eq!(gaussian_height([2, 2], [0, 0], [4, 4], first), 9);
        assert_eq!(gaussian_height([-9, 7], [-9, 7], [-9, 7], |_| -37), -37);
    }
}
