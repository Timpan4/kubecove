//! Offscreen children of one owner often share the entire visible stroke.
//! Keep one representative per direction and bend within each paint layer.
//! Recompute on viewport changes so every fork is present as it scrolls in.
use crate::topology::{EdgeState, Segment, Viewport};
use std::collections::HashSet;

pub(super) struct Trunks {
    top: f32,
    bottom: f32,
    layer: Option<EdgeState>,
    seen: HashSet<(usize, u32, u32, bool)>,
}

impl Trunks {
    pub fn new(view: Viewport, height: f32) -> Self {
        // Leave the stroke and its antialiased edge clear of the clip.
        Self {
            top: (-4. - view.y) / view.zoom,
            bottom: (height + 4. - view.y) / view.zoom,
            layer: None,
            seen: HashSet::new(),
        }
    }

    pub fn keep(&mut self, source: usize, segments: &[Segment], layer: EdgeState) -> bool {
        if self.layer != Some(layer) {
            self.seen.clear();
            self.layer = Some(layer);
        }
        // Only the forward smooth-step route has a single vertical stem
        // between two turns. Its first bend and owner identify the prefix.
        use Segment::{Line, Move, Quad};
        let [
            Move(..),
            Line(..),
            Line(..),
            Quad { to: (x, y), .. },
            Line(tx, ty),
            Quad { to: (_, end_y), .. },
            Line(..),
            Line(..),
        ] = *segments
        else {
            return true;
        };
        let down = end_y > y;
        if x != tx
            || (if down {
                ty <= self.bottom
            } else {
                ty >= self.top
            })
        {
            return true;
        }
        self.seen.insert((source, x.to_bits(), y.to_bits(), down))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::{EdgeState::*, edge_path};

    // Missing a visible turn, merging opposite directions, owners or styles,
    // or retaining every overlapping stem all break high fan-out rendering.
    #[test]
    fn only_identical_offscreen_continuations_share_a_stroke() {
        let mut trunks = Trunks::new(
            Viewport {
                x: 0.,
                y: -100.,
                zoom: 0.5,
            },
            400.,
        );
        let mut keep =
            |source, x, y, state| trunks.keep(source, &edge_path((0., 500.), (x, y)), state);
        assert!(keep(0, 110., 1100., Idle));
        assert!(keep(0, 110., 50., Idle));
        assert!(!keep(0, 110., 10_000., Idle));
        assert!(!keep(0, 110., -500., Idle));
        assert!(keep(1, 110., 1300., Idle));
        assert!(keep(0, 250., 1300., Idle));
        assert!(keep(0, 110., 710., Idle));
        assert!(keep(0, 110., 1005., Idle)); // bend still inside
        assert!(keep(0, 110., 1300., Active));
        assert!(keep(0, 110., 1300., Inactive));
        assert!(keep(0, 110., 1300., Idle)); // preserve layer order
        assert!(keep(0, -50., 1800., Idle)); // reverse routes turn halfway
        assert!(keep(0, -50., 2200., Idle));
    }
}
