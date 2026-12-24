//! How fast a held selection drag scrolls the terminal. xterm's speed depends only on how far the
//! pointer is past the rows. The docked terminal ends at the window's edge, where the pointer runs
//! out of room, so there the time held at the edge makes up for the missing distance.
use std::time::Duration;

// xterm `SelectionService`: DRAG_SCROLL_MAX_THRESHOLD and DRAG_SCROLL_MAX_SPEED.
const THRESHOLD: f32 = 50.;
const MAX_ROWS: f32 = 15.;
/// The least depth to push into. Closer to the window's edge, it reaches into the outermost row.
const MIN_REACH: f32 = 4.;
/// A shorter visit to a cramped edge does not scroll.
const DELAY: Duration = Duration::from_millis(200);
/// From the delay until the speed the push asks for.
const RAMP: Duration = Duration::from_millis(600);

/// The pointer at or past the first or last row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Push {
    pub(super) down: bool,
    /// Pixels past the rows, or not positive while the pointer is still on the outermost row.
    past: f32,
    /// Pixels between the rows and the window's edge.
    room: f32,
}

impl Push {
    /// `y` is measured from the top of the rows, which take `height`. `above` and `below` are the
    /// pixels from the rows to the window's edges.
    pub(super) fn at(y: f32, height: f32, above: f32, below: f32) -> Option<Self> {
        let down = y > height / 2.;
        let (past, room) = if down {
            (y - height, below.max(0.))
        } else {
            (-y, above.max(0.))
        };
        let push = Self { down, past, room };
        (push.depth() > 0.).then_some(push)
    }

    pub(super) fn outside(self) -> bool {
        self.past > 0.
    }

    /// How far the scrolling zone reaches into the rows.
    fn inset(self) -> f32 {
        (MIN_REACH - self.room).max(0.)
    }

    fn depth(self) -> f32 {
        self.past + self.inset()
    }

    /// Rows to scroll in one interval after `held` in the zone.
    pub(super) fn rows(self, held: Duration) -> usize {
        let speed = |share: f32| 1. + share.min(1.) * (MAX_ROWS - 1.);
        let by_distance = speed(self.past.max(0.) / THRESHOLD);
        if self.room >= THRESHOLD {
            return by_distance.round() as usize;
        }
        let Some(ramping) = held.checked_sub(DELAY) else {
            return 0;
        };
        // The window's last pixel starts one pixel before its edge.
        let reach = self.room + self.inset() - 1.;
        let missing = (speed(self.depth() / reach) - by_distance).max(0.);
        let grown = (ramping.as_secs_f32() / RAMP.as_secs_f32()).min(1.);
        (by_distance + missing * grown).round() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEIGHT: f32 = 280.;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// Rows scrolled in two seconds of 50 ms intervals with the pointer held at `y`.
    fn scrolled(y: f32, above: f32, below: f32) -> usize {
        Push::at(y, HEIGHT, above, below).map_or(0, |push| {
            (1..=40).map(|tick| push.rows(ms(tick * 50))).sum()
        })
    }

    // Failure mode: with room outside the rows, the speed no longer follows xterm.
    #[test]
    fn with_room_the_distance_sets_the_speed() {
        for (past, rows) in [(1., 1), (25., 8), (50., 15), (300., 15)] {
            let down = Push::at(HEIGHT + past, HEIGHT, 400., 400.).unwrap();
            let up = Push::at(-past, HEIGHT, 400., 400.).unwrap();
            assert!(down.down && !up.down);
            for held in [0, 5000] {
                assert_eq!((down.rows(ms(held)), up.rows(ms(held))), (rows, rows));
            }
        }
        assert_eq!(Push::at(HEIGHT, HEIGHT, 400., 400.), None);
        assert_eq!(Push::at(0., HEIGHT, 400., 400.), None);
    }

    // Failure mode: at the window's edge the drag crawls, or never scrolls at all because no
    // pixel is left below the rows.
    #[test]
    fn a_drag_held_at_the_windows_edge_keeps_up() {
        let free = scrolled(HEIGHT + 50., 400., 400.);
        for room in 0..50 {
            let room = room as f32;
            let down = scrolled(HEIGHT + room - 1., 400., room);
            let up = scrolled(-(room - 1.), room, 400.);
            assert_eq!(down, up, "room {room}");
            assert!(down * 10 >= free * 6, "room {room}: {down} of {free} rows");
        }
    }

    // Failure mode: a click or short drag beside a cramped edge scrolls the view away.
    #[test]
    fn a_short_visit_to_a_cramped_edge_does_not_scroll() {
        for room in 0..50 {
            let push = Push::at(HEIGHT + room as f32 - 1., HEIGHT, 400., room as f32).unwrap();
            assert_eq!(push.rows(ms(150)), 0, "room {room}");
        }
        // The zone covers only the last pixels of the row, and none of it once there is room.
        assert_eq!(Push::at(HEIGHT - 4., HEIGHT, 400., 0.), None);
        assert_eq!(Push::at(HEIGHT - 1., HEIGHT, 400., 4.), None);
    }

    // Failure mode: holding longer or pushing further slows the scroll or passes xterm's limit.
    #[test]
    fn speed_only_grows_up_to_the_limit() {
        for room in [0., 3., 13., 49.] {
            let mut last = 0;
            for held in (0..2000).step_by(50) {
                let push = Push::at(HEIGHT + room - 1., HEIGHT, 400., room).unwrap();
                let rows = push.rows(ms(held));
                assert!((last..=15).contains(&rows));
                last = rows;
            }
            let mut last = 0;
            for past in 0..80 {
                let rows = Push::at(HEIGHT + past as f32, HEIGHT, 400., room)
                    .map_or(0, |push| push.rows(ms(2000)));
                assert!((last..=15).contains(&rows), "room {room}, past {past}");
                last = rows;
            }
        }
    }
}
