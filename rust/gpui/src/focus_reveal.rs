//! Scrolls a control into view when the keyboard moves focus to it, as browsers do.
//!
//! GPUI leaves a plain scroll area where it is, so Tab could land on a control
//! outside its view. `reveal_focus()` marks a scroll area. While it paints, the
//! controls inside it (`targets.rs`) know the areas around them.
use gpui_kit::{
    A11ySubtreeBuilder, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId,
    InspectorElementId, LayoutId, ListState, Pixels, Point, Role, ScrollHandle,
    StatefulInteractiveElement, WeakFocusHandle, Window, accesskit, point, px,
};
use std::{cell::RefCell, panic::Location};

thread_local! {
    /// The marked scroll areas around the element being painted, outermost first.
    static AREAS: RefCell<Vec<Area>> = const { RefCell::new(Vec::new()) };
    /// The control that last took focus. It scrolls into view once, so the user
    /// can scroll away from it afterwards.
    static SETTLED: RefCell<Option<Settled>> = const { RefCell::new(None) };
}

/// A virtual list paints only the items in view, and Tab reaches only what is
/// painted. This much room around the focused control brings the next item in,
/// also past one without controls.
const LIST_MARGIN: Pixels = px(160.);

#[derive(Clone)]
enum Area {
    Scroll(ScrollHandle),
    List(ListState),
}

struct Settled {
    focus: WeakFocusHandle,
    control: Option<ElementId>,
    /// A virtual list moved for the control. How far is known once it is laid
    /// out again, so the areas around the list follow in the next frame.
    list_moved: bool,
}

pub(crate) trait RevealFocusExt: Element + StatefulInteractiveElement {
    /// Marks a scroll area that has no scroll handle of its own.
    fn reveal_focus(self) -> RevealFocus<Self> {
        RevealFocus {
            inner: Some(self),
            handle: None,
        }
    }

    /// Marks a scroll area and tracks its scroll position with `handle`.
    fn reveal_focus_in(self, handle: &ScrollHandle) -> RevealFocus<Self> {
        RevealFocus {
            inner: Some(self.track_scroll(handle)),
            handle: Some(Area::Scroll(handle.clone())),
        }
    }

    /// Marks the element around a virtual list with this state.
    fn reveal_focus_in_list(self, list: &ListState) -> RevealFocus<Self> {
        RevealFocus {
            inner: Some(self),
            handle: Some(Area::List(list.clone())),
        }
    }
}
impl<E: Element + StatefulInteractiveElement> RevealFocusExt for E {}

/// Transparent forwarding element. See the module comment.
pub(crate) struct RevealFocus<E> {
    /// Empty only while `request_layout` attaches the handle.
    inner: Option<E>,
    handle: Option<Area>,
}

/// The scroll handle of an area that brings none.
struct OwnScroll(ScrollHandle);

impl<E> RevealFocus<E> {
    fn inner(&mut self) -> &mut E {
        self.inner.as_mut().expect("the element is set")
    }
}

impl<E: Element + StatefulInteractiveElement> Element for RevealFocus<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.as_ref().and_then(Element::id)
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        self.inner.as_ref().and_then(Element::source_location)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if self.handle.is_none()
            && let Some(id) = id
        {
            let handle = window.with_element_state(id, |own: Option<OwnScroll>, _| {
                let own = own.unwrap_or_else(|| OwnScroll(ScrollHandle::new()));
                (own.0.clone(), own)
            });
            self.inner = self.inner.take().map(|inner| inner.track_scroll(&handle));
            self.handle = Some(Area::Scroll(handle));
        }
        self.inner().request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner()
            .prepaint(id, inspector, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let handle = self.handle.clone();
        let marked = handle.is_some();
        AREAS.with_borrow_mut(|areas| areas.extend(handle));
        self.inner()
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
        if marked {
            AREAS.with_borrow_mut(Vec::pop);
        }
    }

    fn a11y_role(&self) -> Option<Role> {
        self.inner.as_ref().and_then(Element::a11y_role)
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        if let Some(inner) = &self.inner {
            inner.write_a11y_info(node);
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        self.inner().a11y_synthetic_children(prepaint, builder);
    }
}

/// Call each frame before controls paint: a control that gets focus back after
/// something else had it scrolls into view again.
pub(crate) fn begin_frame(window: &Window, cx: &App) {
    let focused = window.focused(cx).map(|focus| focus.downgrade());
    SETTLED.with_borrow_mut(|settled| {
        if settled.as_ref().map(|settled| &settled.focus) != focused.as_ref() {
            *settled = None;
        }
    });
}

/// The focused control's id, for UI tests. The kit's test observer sees only
/// focus handles that existed before layout, which a control in `targets.rs`
/// that brings no handle has not.
#[doc(hidden)]
pub fn focused_control(window: &Window, cx: &App) -> Option<ElementId> {
    let focused = window.focused(cx)?.downgrade();
    SETTLED.with_borrow(|settled| {
        settled
            .as_ref()
            .filter(|settled| settled.focus == focused)
            .and_then(|settled| settled.control.clone())
    })
}

/// Called while the focused control paints at `bounds`.
pub(crate) fn reveal(
    focus: &FocusHandle,
    control: Option<ElementId>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = focus.downgrade();
    let list_moved = SETTLED.with_borrow_mut(|settled| {
        let settled = settled.as_mut().filter(|settled| settled.focus == focus)?;
        Some(std::mem::take(&mut settled.list_moved))
    });
    if list_moved == Some(false) {
        return;
    }
    let lists_done = list_moved.is_some();
    let mut list_moved = false;
    let mut target = bounds;
    let mut moves = Vec::new();
    if window.last_input_was_keyboard() {
        AREAS.with_borrow(|areas| {
            for area in areas.iter().rev() {
                let list = matches!(area, Area::List(_));
                if list && lists_done {
                    continue;
                }
                let distance = area.distance(target);
                if distance == Point::default() {
                    continue;
                }
                target.origin += distance;
                moves.push((area.clone(), distance));
                if list {
                    list_moved = true;
                    break;
                }
            }
        });
    }
    SETTLED.set(Some(Settled {
        focus,
        control,
        list_moved,
    }));
    if moves.is_empty() {
        return;
    }
    window.defer(cx, move |window, _| {
        for (area, distance) in moves {
            area.move_content(distance);
        }
        window.refresh();
    });
}

impl Area {
    /// How far the content has to move to show `target`.
    fn distance(&self, target: Bounds<Pixels>) -> Point<Pixels> {
        let area = match self {
            Self::Scroll(area) => area,
            Self::List(list) => {
                let view = list.viewport_bounds();
                let free = (view.size.height - target.size.height).max(px(0.));
                let margin = LIST_MARGIN.min(free / 2.);
                let (top, bottom) = (target.top() - margin, target.bottom() + margin);
                return point(px(0.), shift(top, bottom, view.top(), view.bottom()));
            }
        };
        let view = area.bounds();
        let down = shift(target.top(), target.bottom(), view.top(), view.bottom());
        let right = shift(target.left(), target.right(), view.left(), view.right());
        let (offset, max) = (area.offset(), area.max_offset());
        point(
            (offset.x + right).min(px(0.)).max(-max.x) - offset.x,
            (offset.y + down).min(px(0.)).max(-max.y) - offset.y,
        )
    }

    fn move_content(&self, distance: Point<Pixels>) {
        match self {
            Self::Scroll(area) => area.set_offset(area.offset() + distance),
            Self::List(list) => list.scroll_by(-distance.y),
        }
    }
}

/// How far to move `start..end` so it lies in `from..to`. One that does not fit
/// shows its start.
fn shift(start: Pixels, end: Pixels, from: Pixels, to: Pixels) -> Pixels {
    if start < from {
        from - start
    } else if end > to {
        (to - end).max(from - start)
    } else {
        px(0.)
    }
}
