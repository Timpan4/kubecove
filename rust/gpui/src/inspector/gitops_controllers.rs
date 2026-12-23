//! The controller health panel of the GitOps page, as `GitOpsControllerHealth.svelte`.

use super::controls::Variant;
use super::friendly_error::Operation;
use super::{Inspector, delivery_ui as dui, request::Query};
use crate::gitops_surface::{Provider, active_rail_key, controllers as text};
use crate::targets::TestSupportExt;
use crate::theme::{HEADING, Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{
    GitOpsController, GitOpsControllerHealth, GitOpsControllerInstance, GitOpsProvider,
    GitOpsProviderHealth,
};
use std::time::{Duration, Instant};

/// The web query's `staleTime`.
const STALE: Duration = Duration::from_secs(60);
/// `@min-[48rem]`, inside the panel's padding.
const WIDE: f32 = 768.;

#[derive(Default)]
pub(super) struct Controllers {
    /// The context and workspace namespaces `load` belongs to.
    scope: Option<(String, Vec<String>)>,
    load: Query<GitOpsControllerHealth>,
    /// When the shown read started. `None` reads again.
    read_at: Option<Instant>,
    wide: bool,
    argo_open: bool,
    flux_open: bool,
}

impl Controllers {
    /// Drops the last read: a changed kubeconfig source can give a context name another cluster.
    pub(super) fn forget(&mut self) {
        self.scope = None;
        self.load = Query::default();
        self.read_at = None;
    }

    pub(super) fn invalidate(&mut self) {
        self.read_at = None;
    }

    /// Reads again after `STALE`, or at once when the last read failed, as the web query does
    /// when the page is opened or focused.
    pub(super) fn invalidate_stale(&mut self) {
        let failed = self.load.failure().or(self.load.refresh_error()).is_some();
        let retry = failed && !self.load.fetching();
        self.read_at = self.read_at.filter(|read| !retry && read.elapsed() < STALE);
    }

    /// Drops a read in flight, so the page reads again when it is shown.
    pub(super) fn cancel(&mut self) {
        if self.load.fetching() {
            self.load.cancel();
            self.read_at = None;
        }
    }

    fn open(&mut self, provider: Provider) -> &mut bool {
        match provider {
            Provider::Argo => &mut self.argo_open,
            Provider::Flux => &mut self.flux_open,
        }
    }

    fn expanded(&self, provider: Provider) -> bool {
        match provider {
            Provider::Argo => self.argo_open,
            Provider::Flux => self.flux_open,
        }
    }
}

fn provider(health: &GitOpsProviderHealth) -> Provider {
    match health.provider {
        GitOpsProvider::Argo => Provider::Argo,
        GitOpsProvider::Flux => Provider::Flux,
    }
}

/// One line of text that assistive technology and the parity driver read.
fn line(id: String, content: String) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(content.clone())
        .child(ui::muted(ui::xs(content)))
}

impl Inspector {
    /// Reads the controllers for the page's scope, once until invalidated.
    pub(super) fn sync_gitops_controllers(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.gitops_page.controllers.wide = self.frame_width(window) - 26. >= WIDE;
        let context = self.scope.context.clone();
        if context.is_empty() {
            return;
        }
        let namespaces = self
            .scope_workspace()
            .map_or_default(|workspace| workspace.namespaces.clone());
        let scope = Some((context.clone(), namespaces.clone()));
        let state = &mut self.gitops_page.controllers;
        if state.scope == scope && state.read_at.is_some() {
            return;
        }
        if state.scope != scope {
            state.load = Query::default();
            state.scope = scope.clone();
        }
        state.read_at = Some(Instant::now());
        let backend = self.backend.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = crate::read_retry::read(cx.background_executor().clone(), move || {
                backend.gitops_controllers(context.clone(), namespaces.clone())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.gitops_page.controllers.scope == scope {
                    this.gitops_page.controllers.load.settle(result);
                    this.gitops_page.remeasure();
                    cx.notify();
                }
            });
        });
        self.gitops_page.controllers.load.start(task);
    }

    /// The panels of the providers the page shows. With neither detected, both
    /// explain what was read.
    pub(super) fn gitops_controllers(&self, cx: &mut Context<Self>) -> Option<Div> {
        let data = self.gitops.inventory()?;
        let state = &self.gitops_page.controllers;
        let active = if active_rail_key(data, self.gitops_page.focus).starts_with("flux:") {
            Provider::Flux
        } else {
            Provider::Argo
        };
        let error = state.load.refresh_error().or(state.load.failure());
        let panels: Vec<AnyElement> = state
            .load
            .data()
            .into_iter()
            .flat_map(|health| &health.providers)
            .filter(|health| !data.detected() || provider(health) == active)
            .map(|health| self.controllers_panel(health, cx).into_any_element())
            .collect();
        (error.is_some() || !panels.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .children(error.map(|error| {
                    self.partial_read_failure(
                        "GitOps controller health could not load",
                        error,
                        Operation::Resources,
                        cx,
                    )
                }))
                .children(panels)
        })
    }

    fn controllers_panel(&self, health: &GitOpsProviderHealth, cx: &mut Context<Self>) -> Div {
        let provider = provider(health);
        let name = provider.label();
        let expanded = self.gitops_page.controllers.expanded(provider);
        let status = text::provider_status(health);
        let verb = if expanded { "Hide" } else { "Show" };
        let chevron = if expanded {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let toggle = dui::sm_button(Variant::Ghost, "")
            .id(SharedString::from(format!(
                "gitops-controllers-toggle:{name}"
            )))
            .test_support()
            .aria_label(format!("{verb} details for {name} controllers"))
            .aria_expanded(expanded)
            .ml_auto()
            .child(ui::icon(chevron, 12., Tokens::foreground()))
            .child(format!("{verb} details"))
            .on_click(cx.listener(move |this, _, _, cx| {
                let open = this.gitops_page.controllers.open(provider);
                *open = !*open;
                this.gitops_page.remeasure();
                cx.notify();
            }));
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(6.))
            .child(
                ui::text(format!("{name} controllers"), 14., 20.)
                    .font_family(HEADING)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                ui::status_badge(text::provider_tone(health.state), status.clone())
                    .id(SharedString::from(format!(
                        "gitops-controllers-status:{name}"
                    )))
                    .test_support()
                    .aria_label(status),
            )
            .children(text::gap_summary(health).map(|gaps| {
                div()
                    .id(SharedString::from(format!(
                        "gitops-controllers-gaps:{name}"
                    )))
                    .test_support()
                    .aria_label(gaps.clone())
                    .child(ui::xs(gaps).text_color(Palette::amber300()))
            }))
            .child(toggle);
        div()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .shadow_sm()
            .child(header)
            .children(text::provider_detail(health).map(|detail| {
                div().mt(px(4.)).child(line(
                    format!("gitops-controllers-detail:{name}"),
                    detail.to_owned(),
                ))
            }))
            .when(expanded, |panel| {
                let notes = text::provider_notes(health);
                panel
                    .children(
                        health
                            .instances
                            .iter()
                            .enumerate()
                            .map(|(index, instance)| {
                                self.controller_instance(name, index, instance, cx)
                            }),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(Tokens::border())
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(notes.into_iter().enumerate().map(|(index, note)| {
                                line(format!("gitops-controllers-note:{name}:{index}"), note)
                            })),
                    )
            })
    }

    fn controller_instance(
        &self,
        provider: &str,
        index: usize,
        instance: &GitOpsControllerInstance,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = text::instance_title(instance);
        let id = format!("gitops-controllers-instance:{provider}:{index}");
        let last = instance.controllers.len().saturating_sub(1);
        div()
            .mt(px(12.))
            .child(
                div()
                    .id(SharedString::from(id.clone()))
                    .test_support()
                    .aria_label(title.clone())
                    .child(ui::medium(ui::xs(title))),
            )
            .child(
                div()
                    .mt(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(Tokens::border())
                    .children(
                        instance
                            .controllers
                            .iter()
                            .enumerate()
                            .map(|(row, controller)| {
                                self.controller_row(controller, row == last, cx)
                            }),
                    ),
            )
            .children(text::instance_notes(instance).into_iter().enumerate().map(
                |(note, content)| {
                    div()
                        .mt(px(4.))
                        .child(line(format!("{id}:note:{note}"), content))
                },
            ))
    }

    fn controller_row(
        &self,
        controller: &GitOpsController,
        last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (state, tone) = text::state(controller);
        let time = controller
            .last_transition
            .as_deref()
            .and_then(|time| self.exact_timestamp(time));
        let transition = text::transition(controller, time);
        let failing = !controller.failing.is_empty();
        let resource = text::resource(controller, &self.scope.context);
        let cell = |share: f32| div().flex_1().flex_basis(px(share)).min_w_0();
        let identity = cell(260.)
            .child(ui::medium(ui::xs(controller.component.clone())).truncate())
            .child(
                ui::muted(ui::xs(format!("{} {}", controller.kind, controller.name))).truncate(),
            );
        let status = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .w(px(144.))
            .child(ui::status_badge(tone, state))
            .child(ui::xs(text::replicas(controller)));
        let version = cell(200.).child(ui::xs(text::version(controller)));
        let restarts = cell(320.)
            .child(
                ui::xs(text::restarts(controller))
                    .when(failing, |text| text.text_color(Tokens::destructive())),
            )
            .child(ui::muted(ui::xs(transition.clone())));
        let line = || div().flex().items_center().gap(px(12.));
        div()
            .id(SharedString::from(format!(
                "gitops-controller:{}:{}:{}",
                controller.kind, controller.namespace, controller.name
            )))
            .test_support()
            .aria_label(text::label(controller, transition))
            .focusable()
            .tab_index(0)
            .cursor_pointer()
            .px(px(10.))
            .py(px(8.))
            .when(!last, |row| row.border_b_1().border_color(Tokens::border()))
            .hover(|row| row.bg(Tokens::muted().opacity(0.5)))
            .map(|row| {
                if self.gitops_page.controllers.wide {
                    row.child(
                        line()
                            .child(identity)
                            .child(status)
                            .child(version)
                            .child(restarts),
                    )
                } else {
                    row.child(line().child(identity).child(status)).child(
                        line()
                            .mt(px(4.))
                            .items_start()
                            .child(version)
                            .child(restarts),
                    )
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_resource_on(resource.clone(), None, window, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Task;
    use kubecove_lib::models::{AppError, AppErrorKind};

    fn failed() -> Result<GitOpsControllerHealth, AppError> {
        Err(AppError::new("unavailable", AppErrorKind::Cluster))
    }

    #[test]
    fn a_failed_read_is_repeated_when_the_page_opens() {
        let mut state = Controllers {
            read_at: Some(Instant::now()),
            ..Default::default()
        };
        state.load.settle(Ok(GitOpsControllerHealth {
            cluster: "lab".into(),
            providers: Vec::new(),
        }));
        state.invalidate_stale();
        assert!(state.read_at.is_some());

        state.load.settle(failed());
        state.invalidate_stale();
        assert!(state.read_at.is_none());

        // The retry in flight is not restarted.
        state.read_at = Some(Instant::now());
        state.load.start(Task::ready(()));
        state.invalidate_stale();
        assert!(state.read_at.is_some());
    }
}
