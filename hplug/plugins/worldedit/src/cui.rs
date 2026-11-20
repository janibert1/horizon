//! WorldEditCUI v0/v1 text messages, matching the installed Java selection events.
use crate::geometry::Region;
pub fn version(bytes: &[u8]) -> Option<i32> {
    if bytes.len() > 64 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (kind, value) = text.split_once('|')?;
    if !kind.eq_ignore_ascii_case("v") || value.contains('|') {
        return None;
    }
    value.parse().ok()
}
pub fn messages(region: Option<&Region>, protocol: i32) -> Vec<String> {
    let Some(region) = region else {
        return vec!["s|cuboid".into()];
    };
    let area = region.bounding_volume().unwrap_or(0);
    let bounds = || {
        let (lo, hi) = region.bounds();
        vec![
            "s|cuboid".into(),
            format!("p|0|{}|{}|{}|{area}", lo[0], lo[1], lo[2]),
            format!("p|1|{}|{}|{}|{area}", hi[0], hi[1], hi[2]),
        ]
    };
    if protocol < 1 {
        return bounds();
    }
    match region {
        Region::Polygon {
            points,
            min_y,
            max_y,
        } => {
            let mut out = vec!["s|polygon2d".into()];
            out.extend(
                points
                    .iter()
                    .enumerate()
                    .map(|(id, p)| format!("p2|{id}|{}|{}|{area}", p[0], p[1])),
            );
            out.push(format!("mm|{min_y}|{max_y}"));
            out
        }
        Region::Cylinder {
            center,
            radius,
            min_y,
            max_y,
        } => vec![
            "s|cylinder".into(),
            format!(
                "cyl|{}|{min_y}|{}|{}|{}",
                center[0], center[1], radius[0], radius[1]
            ),
            format!("mm|{min_y}|{max_y}"),
        ],
        Region::Ellipsoid { center, radius } => vec![
            "s|ellipsoid".into(),
            format!("e|0|{}|{}|{}", center[0], center[1], center[2]),
            format!(
                "e|1|{}|{}|{}",
                radius[0].floor(),
                radius[1].floor(),
                radius[2].floor()
            ),
        ],
        Region::Global => vec!["s|cuboid".into()],
        _ => bounds(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiates_and_describes_shapes_with_legacy_bounds() {
        assert_eq!(version(b"v|1"), Some(1));
        assert_eq!(version(b"v|1|junk"), None);
        assert_eq!(version(b"v|not-a-number"), None);
        let region = Region::Polygon {
            points: vec![[1, 2], [3, 2], [3, 4]],
            min_y: -2,
            max_y: 5,
        };
        let modern = messages(Some(&region), 1);
        assert_eq!(modern[0], "s|polygon2d");
        assert_eq!(modern[1], "p2|0|1|2|72");
        assert_eq!(modern.last().unwrap(), "mm|-2|5");
        let legacy = messages(Some(&region), 0);
        assert_eq!(legacy, vec!["s|cuboid", "p|0|1|-2|2|72", "p|1|3|5|4|72"]);
    }
}
