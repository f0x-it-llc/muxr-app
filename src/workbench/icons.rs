//! The strip's mode marks, filled outlines on a 24-unit box; a hole winds opposite to its outline.

use frust::IconSource;

/// A terminal window with a prompt chevron and a cursor line.
pub const SESSION_MARK: IconSource = IconSource {
    d: "M 4 4 H 20 Q 22 4 22 6 V 18 Q 22 20 20 20 H 4 Q 2 20 2 18 V 6 Q 2 4 4 4 Z \
        M 4 6 V 18 H 20 V 6 Z M 6 9.4 L 7.4 8 L 11.4 12 L 7.4 16 L 6 14.6 L 8.6 12 Z \
        M 12 14 H 17 V 16 H 12 Z",
    design: 24.0,
};

/// Four rounded squares in a two by two grid.
pub const MAP_MARK: IconSource = IconSource {
    d: "M 4.5 3 H 9.5 Q 11 3 11 4.5 V 9.5 Q 11 11 9.5 11 H 4.5 Q 3 11 3 9.5 V 4.5 \
        Q 3 3 4.5 3 Z M 5 5 V 9 H 9 V 5 Z \
        M 14.5 3 H 19.5 Q 21 3 21 4.5 V 9.5 Q 21 11 19.5 11 H 14.5 Q 13 11 13 9.5 V 4.5 \
        Q 13 3 14.5 3 Z M 15 5 V 9 H 19 V 5 Z \
        M 4.5 13 H 9.5 Q 11 13 11 14.5 V 19.5 Q 11 21 9.5 21 H 4.5 Q 3 21 3 19.5 V 14.5 \
        Q 3 13 4.5 13 Z M 5 15 V 19 H 9 V 15 Z \
        M 14.5 13 H 19.5 Q 21 13 21 14.5 V 19.5 Q 21 21 19.5 21 H 14.5 Q 13 21 13 19.5 V 14.5 \
        Q 13 13 14.5 13 Z M 15 15 V 19 H 19 V 15 Z",
    design: 24.0,
};

/// A heartbeat line: flat, a spike up, a spike down, flat.
pub const MONITOR_MARK: IconSource = IconSource {
    d: "M 2 11 H 6.36 L 10.19 2.71 L 14.19 15.71 L 16.36 11 H 22 V 13 H 17.64 L 13.81 21.29 \
        L 9.81 8.29 L 7.64 13 H 2 Z",
    design: 24.0,
};

#[cfg(test)]
mod tests {
    use kurbo::{BezPath, PathEl};

    use super::*;

    #[test]
    fn every_mark_parses_and_stays_inside_its_box() {
        for mark in [SESSION_MARK, MAP_MARK, MONITOR_MARK] {
            let path = BezPath::from_svg(mark.d).expect("valid path data");
            let points: Vec<_> = path
                .elements()
                .iter()
                .flat_map(|element| match *element {
                    PathEl::MoveTo(a) | PathEl::LineTo(a) => vec![a],
                    PathEl::QuadTo(a, b) => vec![a, b],
                    PathEl::CurveTo(a, b, c) => vec![a, b, c],
                    PathEl::ClosePath => Vec::new(),
                })
                .collect();
            assert!(!points.is_empty(), "{}", mark.d);
            for point in points {
                assert!(
                    (0.0..=mark.design).contains(&point.x)
                        && (0.0..=mark.design).contains(&point.y),
                    "{point:?} outside the box in {}",
                    mark.d
                );
            }
        }
    }
}
