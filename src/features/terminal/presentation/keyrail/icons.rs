//! The rail's own marks, filled outlines on a 24-unit box; a hole winds opposite to its outline.

use frust::IconSource;

/// An outlined upward arrow: the Shift mark.
pub const SHIFT_MARK: IconSource = IconSource {
    d: "M 12 3 L 21 13 H 16 V 21 H 8 V 13 H 3 Z M 12 6.2 L 7.6 11 H 10 V 19 H 14 V 11 H 16.4 Z",
    design: 24.0,
};

/// A leftward arrow against a stop bar: the back-tab mark.
pub const BACK_TAB_MARK: IconSource = IconSource {
    d: "M 3 5 H 5 V 19 H 3 Z M 7 12 L 13 6 L 14.4 7.4 L 10.8 11 H 21 V 13 H 10.8 L 14.4 16.6 \
        L 13 18 Z",
    design: 24.0,
};

/// A window split into three panes: one left, two stacked on the right.
pub const MUX_PANES: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 18 H 11 V 6 Z M 13 6 V 11 H 19 V 6 Z M 13 13 V 18 H 19 V 13 Z",
    design: 24.0,
};

pub const SPLIT_RIGHT: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 18 H 11 V 6 Z M 13 6 V 18 H 19 V 6 Z",
    design: 24.0,
};

pub const SPLIT_DOWN: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 11 H 19 V 6 Z M 5 13 V 18 H 19 V 13 Z",
    design: 24.0,
};

pub const FLOAT_PANE: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 18 H 19 V 6 Z M 10 9 H 17 V 15 H 10 Z",
    design: 24.0,
};

pub const NEXT_PANE: IconSource = IconSource {
    d: "M 4 7 H 16 V 4 L 20 8 L 16 12 V 9 H 4 Z M 20 15 H 8 V 12 L 4 16 L 8 20 V 17 H 20 Z",
    design: 24.0,
};
