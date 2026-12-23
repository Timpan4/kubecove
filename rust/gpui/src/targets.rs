//! Names the element an input reached, for the interaction recorder.
//!
//! `test_support()` here replaces `gpui_kit::TestSupportExt`: it keeps the
//! test-only observation and also wraps the element in [`Targeted`], which
//! exists in every build. While the recorder runs, a targeted element keeps its
//! hitbox and focus handle in GPUI element state, so a click resolves to the
//! deepest hovered element and a key to the deepest focused one. Element state
//! also survives cached-view replay, so cached subtrees still resolve.
//!
//! A target is named by its accessibility role and the source line that called
//! `test_support()`, which `#[track_caller]` fixes at compile time. Element ids
//! are never read: many are built from container names, keys and other cluster
//! data, and any filter on id text still passes a cluster name that equals an
//! allowed word. Labels and text are never read either. A helper that builds
//! many controls names them all by its own `test_support()` line.
//!
//! The wrapper is also where a control joins the tab order. See
//! [`Targeted::join_tab_order`].
use crate::theme::Tokens;
use gpui_kit::{
    App, Bounds, BoxShadow, Div, Element, ElementId, FocusHandle, GlobalElementId, Hitbox,
    InspectorElementId, InteractiveElement, Interactivity, LayoutId, Pixels, Styled, Window,
    accesskit, div, point, px,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    panic::Location,
    rc::{Rc, Weak},
};

thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static REGISTRY: RefCell<HashMap<GlobalElementId, Weak<Target>>> = RefCell::default();
}

struct Target {
    name: String,
    depth: usize,
    hitbox: RefCell<Option<Hitbox>>,
    focus: RefCell<Option<FocusHandle>>,
}

/// Starts or stops registering targets. Starting needs a full redraw so
/// already painted and cached elements register.
pub(crate) fn set_recording(recording: bool) {
    RECORDING.set(recording);
    if !recording {
        REGISTRY.with_borrow_mut(HashMap::clear);
    }
}

fn deepest(matches: impl Fn(&Target) -> bool) -> Option<String> {
    REGISTRY.with_borrow_mut(|registry| {
        registry.retain(|_, target| target.strong_count() > 0);
        registry
            .values()
            .filter_map(Weak::upgrade)
            .filter(|target| matches(target))
            .max_by_key(|target| target.depth)
            .map(|target| target.name.clone())
    })
}

/// The deepest registered element under the pointer.
pub(crate) fn hovered(window: &Window) -> Option<String> {
    deepest(|target| {
        target
            .hitbox
            .borrow()
            .as_ref()
            .is_some_and(|hitbox| hitbox.is_hovered(window))
    })
}

/// The deepest registered element that holds or contains focus.
pub(crate) fn focused(window: &Window, cx: &App) -> Option<String> {
    deepest(|target| {
        target
            .focus
            .borrow()
            .as_ref()
            .is_some_and(|focus| focus.contains_focused(window, cx))
    })
}

/// `<role> [src=<file>:<line>]`, with `/` separators on every platform so
/// recordings compare across machines.
fn target_name(role: Option<gpui_kit::Role>, source: &Location<'static>) -> String {
    let source = format!(
        "[src={}:{}]",
        source.file().replace('\\', "/"),
        source.line()
    );
    match role {
        Some(role) => format!("{} {source}", format!("{role:?}").to_lowercase()),
        None => source,
    }
}

/// What the app's `test_support()` returns.
pub(crate) type ObservedElement<E> = gpui_kit::base::ObservedElement<Targeted<E>>;

/// The app's `test_support()`. See the module comment.
pub(crate) trait TestSupportExt:
    Element<PrepaintState = Option<Hitbox>> + InteractiveElement + Sized
{
    #[track_caller]
    fn test_support(self) -> ObservedElement<Self> {
        gpui_kit::TestSupportExt::test_support(Targeted {
            inner: self,
            focus: None,
            pointer_only: false,
            source: Location::caller(),
        })
    }

    /// `test_support()` for an element whose click repeats what another control
    /// or key does, such as a table row around its name button or a tree row's
    /// chevron. It answers the pointer and stays out of the tab order.
    #[track_caller]
    fn pointer_target(self) -> ObservedElement<Self> {
        gpui_kit::TestSupportExt::test_support(Targeted {
            inner: self,
            focus: None,
            pointer_only: true,
            source: Location::caller(),
        })
    }
}
impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement> TestSupportExt for E {}

/// Transparent forwarding element. See the module comment.
pub struct Targeted<E> {
    inner: E,
    focus: Option<FocusHandle>,
    pointer_only: bool,
    source: &'static Location<'static>,
}

/// The focus handle of a control that brings none of its own.
struct AutoStop(FocusHandle);

/// Marks keyboard focus without moving the layout: the control's own border in
/// the ring color, or a ring inside the edges of a control without a border.
pub(crate) fn focus_ring<E: InteractiveElement>(element: E, bordered: bool) -> E {
    element.focus_visible(|style| {
        if bordered {
            style.border_color(Tokens::ring())
        } else {
            style.shadow(vec![BoxShadow {
                color: Tokens::ring(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: true,
            }])
        }
    })
}

fn bordered(interactivity: &Interactivity) -> bool {
    let widths = &interactivity.base_style.border_widths;
    [widths.top, widths.right, widths.bottom, widths.left]
        .iter()
        .all(|width| width.is_some_and(|width| !width.is_zero()))
}

impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement> Element for Targeted<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = Option<Hitbox>;
    fn id(&self) -> Option<ElementId> {
        Element::id(&self.inner)
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }
    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if let Some(id) = id {
            self.join_tab_order(id, window, cx);
        }
        self.inner.request_layout(id, inspector, window, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Hitbox> {
        let hitbox = self
            .inner
            .prepaint(id, inspector, bounds, layout, window, cx);
        if RECORDING.get()
            && let Some(global_id) = id
        {
            self.register(global_id, hitbox.clone(), window);
        }
        hitbox
    }
    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(focus) = self.focus.as_ref().filter(|focus| focus.is_focused(window)) {
            crate::focus_reveal::reveal(focus, Element::id(&self.inner), bounds, window, cx);
        }
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
    }
    fn a11y_role(&self) -> Option<gpui_kit::Role> {
        self.inner.a11y_role()
    }
    fn write_a11y_info(&self, node: &mut gpui_kit::accesskit::Node) {
        self.inner.write_a11y_info(node);
    }
    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Option<Hitbox>,
        builder: &mut gpui_kit::A11ySubtreeBuilder,
    ) {
        self.inner.a11y_synthetic_children(prepaint, builder);
    }
}

impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement> Targeted<E> {
    /// Makes a control with a click handler a tab stop that shows its focus, as
    /// the web's native buttons and links are. GPUI then turns Enter and Space
    /// into its click. A control that manages its own focus is left alone.
    ///
    /// Disabled controls are dimmed or have no click handler, and Tab skips
    /// them. One that is disabled while it holds focus keeps the focus, so Tab
    /// goes on from its place and not from the top of the window.
    fn join_tab_order(&mut self, id: &GlobalElementId, window: &mut Window, cx: &mut App) {
        if self.pointer_only || self.focus.is_some() {
            return;
        }
        // GPUI has no getter for click handlers or focus. The accessibility node reports both.
        let mut node = accesskit::Node::new(accesskit::Role::Unknown);
        self.inner.write_a11y_info(&mut node);
        if node.supports_action(accesskit::Action::Focus) {
            return;
        }
        let interactivity = self.inner.interactivity();
        let dimmed = interactivity
            .base_style
            .opacity
            .is_some_and(|opacity| opacity < 1.);
        let clickable = node.supports_action(accesskit::Action::Click);
        if !clickable && !dimmed {
            return;
        }
        let enabled = clickable && !dimmed;
        let focus = window.with_element_state(id, |stop: Option<AutoStop>, _| {
            let stop = stop.unwrap_or_else(|| AutoStop(cx.focus_handle()));
            (stop.0.clone(), stop)
        });
        if !enabled && !focus.is_focused(window) {
            return;
        }
        let focus = focus.tab_stop(enabled);
        // `track_focus` takes its element by value, so a `Div` carries the interactivity over.
        let mut carrier: Div = div();
        *carrier.interactivity() = std::mem::take(interactivity);
        let bordered = bordered(carrier.interactivity());
        let mut carrier = focus_ring(carrier.track_focus(&focus), bordered);
        *interactivity = std::mem::take(carrier.interactivity());
        self.focus = Some(focus);
    }

    fn register(&self, global_id: &GlobalElementId, hitbox: Option<Hitbox>, window: &mut Window) {
        let role = self.inner.a11y_role();
        let focus = self.focus.clone();
        let source = self.source;
        window.with_element_state(global_id, |state: Option<Rc<Target>>, _| {
            let target = state.unwrap_or_else(|| {
                Rc::new(Target {
                    name: target_name(role, source),
                    depth: global_id.len(),
                    hitbox: RefCell::default(),
                    focus: RefCell::default(),
                })
            });
            *target.hitbox.borrow_mut() = hitbox;
            *target.focus.borrow_mut() = focus;
            REGISTRY.with_borrow_mut(|registry| {
                registry.insert(global_id.clone(), Rc::downgrade(&target));
            });
            ((), target)
        });
    }
}

impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement + gpui_kit::Styled>
    gpui_kit::Styled for Targeted<E>
{
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        self.inner.style()
    }
}
impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement> InteractiveElement
    for Targeted<E>
{
    fn interactivity(&mut self) -> &mut gpui_kit::Interactivity {
        self.inner.interactivity()
    }
    fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self.inner = self.inner.track_focus(focus);
        self
    }
}
impl<E: Element<PrepaintState = Option<Hitbox>> + InteractiveElement + gpui_kit::ParentElement>
    gpui_kit::ParentElement for Targeted<E>
{
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui_kit::AnyElement>) {
        self.inner.extend(elements);
    }
}
impl<E: Element<PrepaintState = Option<Hitbox>> + gpui_kit::StatefulInteractiveElement>
    gpui_kit::StatefulInteractiveElement for Targeted<E>
{
}
