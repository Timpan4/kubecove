//! Trackpad pinch zoom for the ownership map and Network Flow.
use super::Inspector;
use gpui_kit::{DispatchPhase, Entity, Hitbox, PinchEvent, TouchPhase, Window};

/// The fingers' spread relative to the start of the running pinch.
pub(super) struct PinchScale(f32);

impl Default for PinchScale {
    fn default() -> Self {
        Self(1.)
    }
}

impl PinchScale {
    /// The zoom factor of one event. macOS and Windows send the change relative to the last
    /// event. Wayland and X11 (`from_start`) send the difference between two scales measured
    /// from the start of the gesture.
    fn factor(&mut self, phase: TouchPhase, delta: f32, from_start: bool) -> f32 {
        if !from_start {
            return 1. + delta;
        }
        if matches!(phase, TouchPhase::Started) {
            self.0 = 1.;
        }
        let previous = self.0;
        self.0 = (previous + delta).max(f32::EPSILON);
        self.0 / previous
    }
}

/// Zooms the map on a pinch over `hitbox`. Call during paint.
///
/// `on_pinch` drops the gesture after a key press until the pointer moves, because it uses the
/// hover test. This uses the test that scrolling uses.
pub(super) fn listen(hitbox: Hitbox, inspector: Entity<Inspector>, window: &mut Window) {
    window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !hitbox.should_handle_scroll(window) {
            return;
        }
        inspector.update(cx, |this, cx| {
            let factor = this.map.pinch.factor(
                event.phase,
                event.delta,
                cfg!(any(target_os = "linux", target_os = "freebsd")),
            );
            // The start and end of a gesture can carry no change.
            if factor != 1. {
                let (origin_x, origin_y) = this.map.origin.get();
                let anchor = (
                    f32::from(event.position.x) - origin_x,
                    f32::from(event.position.y) - origin_y,
                );
                this.zoom_map_about(factor, anchor, cx);
            }
        });
        cx.stop_propagation();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(pinch: &mut PinchScale, deltas: &[f32], from_start: bool) -> f32 {
        let started = pinch.factor(TouchPhase::Started, 0., from_start);
        deltas.iter().fold(started, |zoom, delta| {
            zoom * pinch.factor(TouchPhase::Moved, *delta, from_start)
        })
    }

    #[test]
    fn deltas_from_the_gesture_start_add_up_to_the_finger_spread() {
        let mut pinch = PinchScale::default();
        assert!((total(&mut pinch, &[0.1; 10], true) - 2.).abs() < 1e-4);
        // The next gesture starts from 1 again.
        assert!((total(&mut pinch, &[-0.05; 10], true) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn relative_deltas_compound() {
        let mut pinch = PinchScale::default();
        assert!((total(&mut pinch, &[0.5, 0.5], false) - 2.25).abs() < 1e-4);
    }
}
