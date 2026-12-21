//! The Namespaces page, mirroring `NamespaceList.svelte`: a table of the
//! context's namespaces with ages and created times, and its empty, error and
//! loading states. A namespace's name opens that namespace's Pods through the
//! same guarded tree selection as its `Pod` row in the sidebar.

mod events;

use super::{Inspector, Page, friendly_error::Operation, request::Fetch};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, FontWeight, KeyDownEvent, SharedString,
    Window, div, prelude::*, px,
};
use kubecove_lib::models::{AppError, NamespaceSummary};
use std::cell::RefCell;
use std::collections::HashMap;

/// The page's read of the context's namespaces, and one focus handle per name
/// control, so keyboard focus survives re-renders.
#[derive(Default)]
pub(super) struct NamespaceListState {
    pub(super) fetch: Fetch<Vec<NamespaceSummary>, AppError>,
    events: Option<events::EventView>,
    focus: RefCell<HashMap<String, FocusHandle>>,
}

impl NamespaceListState {
    /// The handle for one namespace's name control. It is the tab stop, and the
    /// cache keeps it across re-renders.
    fn focus_handle(&self, name: &str, cx: &mut App) -> FocusHandle {
        self.focus
            .borrow_mut()
            .entry(name.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

impl Inspector {
    /// `View all` opens the page and clears the tree's leaf selection, as the
    /// web's `selectFromTree({ type: "section", section: "namespaces" })` does.
    pub(super) fn open_namespace_list(&mut self, cx: &mut Context<Self>) {
        self.open_page(Page::Namespaces, cx);
        if self.page == Page::Namespaces {
            self.sidebar_tree.selected = None;
        }
    }

    /// Reads the namespaces each time the page loads and when the context changes.
    /// A new read drops the previous task, which cancels it.
    pub(super) fn load_namespace_list(&mut self, cx: &mut Context<Self>) {
        self.namespace_list.events = None;
        self.namespace_list.focus.get_mut().clear();
        let context = self.scope.context.clone();
        if context.is_empty() {
            self.namespace_list.fetch = Fetch::Idle;
            cx.notify();
            return;
        }
        let read = crate::backend::namespaces_for_context(self.backend.clone(), context);
        let read = self.timings.measure("list_namespaces", read);
        self.namespace_list.fetch = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.namespace_list.fetch = match result {
                    Ok(namespaces) => Fetch::Ready(namespaces),
                    Err(error) => Fetch::Failed(error),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens one namespace's Pods as the web's `selectNode` on its `Pod` row
    /// does: the same draft guard, the same workspace context, and only that
    /// namespace. The path is the sidebar row's, so the row shows as selected.
    fn open_namespace_pods(
        &mut self,
        namespace: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigation_open = false;
        let path = format!("{namespace}/Workloads/Pod");
        self.navigate_or_defer(window, cx, move |this, window, cx| {
            this.tree_select(path.clone(), Some(namespace), &["Pod"], window, cx);
            this.sidebar_tree.select_external(path);
        });
    }

    pub(super) fn namespace_list_page(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(view) = &self.namespace_list.events
            && view.context == self.scope.context
        {
            return self.workspace_events_page(view, cx);
        }
        let pending = !self.scope.context.is_empty()
            && matches!(
                self.namespace_list.fetch,
                Fetch::Idle | Fetch::Loading { .. }
            );
        let phase = self.loading.phase("namespace-list", pending);
        let body = if self.scope.context.is_empty() {
            no_context()
        } else {
            match &self.namespace_list.fetch {
                // NamespaceList.svelte checks the error before the loading state.
                Fetch::Failed(error) => self.page_read_failure(
                    "Failed to load namespaces",
                    error,
                    Operation::Resources,
                    cx,
                ),
                _ if phase.shown() => loading(),
                Fetch::Idle | Fetch::Loading { .. } => div().into_any_element(),
                _ if !phase.ready() => div().into_any_element(),
                Fetch::Ready(namespaces) if namespaces.is_empty() => empty(),
                Fetch::Ready(namespaces) => self.namespace_table(namespaces, cx).into_any_element(),
            }
        };
        let count = self
            .namespace_list
            .fetch
            .ready()
            .filter(|namespaces| !namespaces.is_empty() && phase.ready())
            .map(Vec::len);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w_full()
            .max_w(px(1024.))
            .mx_auto()
            .p(px(16.))
            .when_some(self.loading.reveal("namespace-list"), |page, opacity| {
                page.opacity(opacity)
            })
            .when(!self.scope.context.is_empty(), |page| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(ui::semibold(ui::sm("Namespaces")))
                        .when_some(count, |row, count| {
                            row.child(ui::outline_badge(count.to_string()))
                        })
                        .child(div().flex_1())
                        .child(self.events_launcher(None, cx)),
                )
            })
            .child(body)
            .into_any_element()
    }

    fn namespace_table(&self, namespaces: &[NamespaceSummary], cx: &mut Context<Self>) -> Div {
        let mut table = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(Tokens::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(32.))
                    .px(px(12.))
                    .bg(Tokens::card())
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(
                        ui::muted(ui::xs("Name"))
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(ui::muted(ui::xs("Age")).w(px(96.)))
                    .child(ui::muted(ui::xs("Created")).w(px(180.)))
                    .child(div().w(px(72.))),
            );
        for namespace in namespaces {
            let created = self.timestamp_label(&namespace.age, namespace.created_at.as_deref());
            let focus = self.namespace_list.focus_handle(&namespace.name, cx);
            let click_name = namespace.name.clone();
            let key_name = namespace.name.clone();
            // The name is the row's control, as the web's name button is: a tab
            // stop that Enter and Space activate as a click does.
            let name = div()
                .id(SharedString::from(format!(
                    "namespace-pods:{}",
                    namespace.name
                )))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(namespace.name.clone())
                .aria_description(format!("Show Pods in {}", namespace.name))
                .track_focus(&focus)
                .flex_1()
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .rounded(px(2.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .focus_visible(|style| style.border_color(Tokens::ring()))
                .child(
                    ui::xs(namespace.name.clone())
                        .text_color(Tokens::primary())
                        .truncate()
                        .font_weight(FontWeight::MEDIUM),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open_namespace_pods(click_name.clone(), window, cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        this.open_namespace_pods(key_name.clone(), window, cx);
                    }
                }));
            table = table.child(
                div()
                    .id(SharedString::from(format!(
                        "namespace-row:{}",
                        namespace.name
                    )))
                    .test_support()
                    .aria_label(namespace.name.clone())
                    .aria_description(namespace.age.clone())
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(32.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    // `TableRow.svelte`: `transition-colors hover:bg-muted/50`.
                    .child(
                        crate::control_motion::hover_fill(
                            gpui_kit::transparent_black(),
                            Tokens::muted().opacity(0.5),
                        )
                        .under_border(0., 0., 1., 0.),
                    )
                    .child(name)
                    .child(ui::xs(namespace.age.clone()).w(px(96.)).truncate())
                    .child(ui::xs(created).w(px(180.)).truncate())
                    .child(
                        div()
                            .w(px(72.))
                            .child(self.events_launcher(Some(namespace.name.clone()), cx)),
                    ),
            );
        }
        table
    }
}

fn no_context() -> AnyElement {
    empty_state(
        "No cluster context",
        "Select a workspace with a cluster context.",
    )
}

fn empty() -> AnyElement {
    empty_state(
        "No namespaces found",
        "No namespaces returned for this context.",
    )
}

fn empty_state(title: &'static str, description: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .min_h(px(160.))
        .border_1()
        .border_color(Tokens::border())
        .child(
            ui::semibold(ui::sm(title))
                .id(SharedString::from(format!("namespaces-empty:{title}")))
                .test_support()
                .aria_label(title),
        )
        .child(ui::muted(ui::xs(description)))
        .into_any_element()
}

fn loading() -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .min_h(px(160.))
        .child(ui::spinner(16., Tokens::muted_foreground()))
        .child(ui::muted(ui::sm("Loading namespaces")))
        .into_any_element()
}
