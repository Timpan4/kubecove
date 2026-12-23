//! The Kubeconfig settings category, mirroring `KubeconfigSettings.svelte`.
//! Sources read and write through the backend's typed commands. Remote mode saves the
//! environment variable, server paths, removals, reordering and labels on the server; file
//! picks need this desktop's filesystem, so remote mode does not offer them.

use super::Inspector;
use super::controls::{Variant, button, inert_button};
use super::loading::Phase;
use super::overlay_motion::Tooltip;
use super::settings_page::{Observed, settings_row, switch};
use crate::backend::{Backend, KubeconfigSourcesSummary};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::{Context, Div, SharedString, Window, div, prelude::*, px};

/// What settling a kubeconfig sources read does beyond showing the sources.
enum SourceRead {
    /// A plain read.
    Load,
    /// A saved change. `draft` is the path text it submitted, if it submitted one.
    Change { draft: Option<String> },
}

impl Inspector {
    pub(super) fn kubeconfig_sources_read(
        &self,
        cx: &Context<Self>,
    ) -> crate::backend::Read<KubeconfigSourcesSummary> {
        let backend = self.backend.clone();
        crate::read_retry::read(cx.background_executor().clone(), move || {
            backend.kubeconfig_sources()
        })
    }

    /// `remoteFilesystem` in the web: paths refer to files on the connected server.
    fn remote_mode(&self) -> bool {
        self.settings.integrations.remote.is_some()
    }

    fn kubeconfig_path_entry(
        &self,
        index: usize,
        entry: &kubecove_lib::commands::kubeconfig::KubeconfigPathEntry,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Observed {
        let disabled = self.settings.source_change.is_some()
            || self.backend.kubeconfig_source_edits_unavailable().is_some();
        let path = entry.path.clone();
        div()
            .id(SharedString::from(format!("kubeconfig-path:{path}")))
            .test_support()
            .aria_label(path.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(8.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::medium(ui::xs(
                            path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned(),
                        ))
                        .truncate(),
                    )
                    .child(ui::muted(ui::xs(path.clone())).truncate()),
            )
            .children(
                [
                    ("Move kubeconfig path up", "arrow-up", index.checked_sub(1)),
                    (
                        "Move kubeconfig path down",
                        "arrow-down",
                        (index + 1 < count).then_some(index + 1),
                    ),
                ]
                .into_iter()
                .map(|(label, icon, target)| {
                    // Row buttons share labels, so each id names its path.
                    button(Variant::Ghost, 24., disabled || target.is_none())
                        .id(SharedString::from(format!(
                            "kubeconfig-path-button:{label}:{path}"
                        )))
                        .test_support()
                        .aria_label(label)
                        .child(ui::icon(icon, 14., Tokens::foreground()))
                        .when(!disabled && target.is_some(), |button| {
                            button.on_click(cx.listener(move |this, _, window, cx| {
                                let Some(Ok(sources)) = &this.settings.sources else {
                                    return;
                                };
                                let mut paths: Vec<_> = sources
                                    .paths
                                    .iter()
                                    .map(|entry| entry.path.clone())
                                    .collect();
                                let Some(target) = target
                                    .filter(|target| *target < paths.len() && index < paths.len())
                                else {
                                    return;
                                };
                                paths.swap(index, target);
                                this.change_kubeconfig(None, window, cx, move |backend| {
                                    backend.reorder_kubeconfig_paths(paths)
                                });
                            }))
                        })
                }),
            )
            .child(
                button(Variant::Ghost, 24., disabled)
                    .id(SharedString::from(format!(
                        "kubeconfig-path-button:Remove kubeconfig path:{path}"
                    )))
                    .test_support()
                    .aria_label("Remove kubeconfig path")
                    .child(ui::icon("trash-2", 14., Tokens::foreground()))
                    .when(!disabled, |button| {
                        button.on_click(cx.listener(move |this, _, window, cx| {
                            let path = path.clone();
                            this.change_kubeconfig(None, window, cx, move |backend| {
                                backend.remove_kubeconfig_path(path)
                            });
                        }))
                    }),
            )
    }

    /// Shows the sources a read returned and refills the env var draft.
    pub(super) fn run_kubeconfig(
        &mut self,
        read: crate::backend::Read<KubeconfigSourcesSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_kubeconfig(read, SourceRead::Load, window, cx);
    }

    /// `runSourceUpdate`: asks about the dock's sessions, which the change ends, then
    /// applies the sources the saved change returned.
    fn change_kubeconfig(
        &mut self,
        draft: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&dyn Backend) -> crate::backend::Read<KubeconfigSourcesSummary> + 'static,
    ) {
        self.end_sessions(window, cx, move |this, window, cx| {
            let read = change(this.backend.as_ref());
            this.settle_kubeconfig(read, SourceRead::Change { draft }, window, cx);
        });
    }

    fn settle_kubeconfig(
        &mut self,
        read: crate::backend::Read<KubeconfigSourcesSummary>,
        kind: SourceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settings.source_change = None;
                match result {
                    Ok(sources) => {
                        let value = sources.kubeconfig_env_var.clone();
                        this.settings
                            .env_var
                            .update(cx, |input, cx| input.set_value(value, window, cx));
                        if let SourceRead::Change { draft } = kind {
                            if let Some(draft) = draft {
                                this.clear_path_drafts(&draft, window, cx);
                            }
                            this.apply_source_change(sources.clone(), window, cx);
                        }
                        this.settings.sources = Some(Ok(sources));
                    }
                    Err(error) => this.settings.sources = Some(Err(error.message)),
                }
                cx.notify();
            });
        });
        self.settings.source_change = Some(change.into());
        cx.notify();
    }

    /// Clears each path field that still holds `submitted`, as `addPastedPaths` clears its
    /// draft. Text typed while the save ran stays.
    fn clear_path_drafts(&mut self, submitted: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.settings;
        if state.server_path.read(cx).value() == submitted {
            state
                .server_path
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        if state.pasted_paths.read(cx).value() == submitted {
            state
                .pasted_paths
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Picks files first, so a cancelled picker asks nothing and ends no session.
    fn choose_kubeconfig_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.backend.pick_kubeconfig_paths();
        let pick = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settings.source_change = None;
                match result {
                    Ok(paths) if paths.is_empty() => {}
                    Ok(paths) => this.change_kubeconfig(None, window, cx, move |backend| {
                        backend.add_kubeconfig_paths(paths)
                    }),
                    Err(error) => this.settings.sources = Some(Err(error.message)),
                }
                cx.notify();
            });
        });
        self.settings.source_change = Some(pick.into());
        cx.notify();
    }

    fn save_env_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.settings.env_var.read(cx).value().to_string();
        self.change_kubeconfig(None, window, cx, move |backend| {
            backend.set_kubeconfig_env_var(value)
        });
    }

    fn reset_env_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_kubeconfig(None, window, cx, |backend| {
            backend.set_kubeconfig_env_var(String::new())
        });
    }

    fn toggle_source_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(sources)) = &self.settings.sources else {
            return;
        };
        let read = self
            .backend
            .set_show_kubeconfig_source_labels(!sources.show_source_labels);
        // Labels do not change the source, so sessions continue.
        self.settle_kubeconfig(read, SourceRead::Change { draft: None }, window, cx);
    }

    /// `addServerPath` in the web's remote mode: one typed path on the server.
    fn add_server_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.settings.server_path.read(cx).value().to_string();
        self.add_paths_draft(value, window, cx);
    }

    /// `addPastedPaths` in local mode.
    fn add_pasted_paths(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.settings.pasted_paths.read(cx).value().to_string();
        self.add_paths_draft(value, window, cx);
    }

    fn add_paths_draft(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if value.trim().is_empty() {
            return;
        }
        self.change_kubeconfig(Some(value.clone()), window, cx, move |backend| {
            backend.add_kubeconfig_paths(vec![value])
        });
    }

    pub(super) fn kubeconfig_section(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.settings;
        let remote = self.remote_mode();
        // File picks are the only source change that stays local-only.
        let source_edits = self.backend.kubeconfig_source_edits_unavailable();
        let edits_disabled = source_edits.is_some() || state.source_change.is_some();
        let (label, description, show, error) = match &state.sources {
            None => (
                "KUBECONFIG".to_owned(),
                "Loading kubeconfig sources.".to_owned(),
                false,
                None,
            ),
            Some(Ok(sources)) => (
                sources.source_label.clone(),
                if remote {
                    format!(
                        "{}. Paths refer to files on the KubeCove server.",
                        sources.source_label
                    )
                } else {
                    format!(
                        "{}. Full file paths are shown only here.",
                        sources.source_label
                    )
                },
                sources.show_source_labels,
                None,
            ),
            Some(Err(error)) => (
                "KUBECONFIG".to_owned(),
                "Loading kubeconfig sources.".to_owned(),
                false,
                Some(error.clone()),
            ),
        };
        let loading = self
            .loading
            .phase("kubeconfig-sources", state.sources.is_none());
        let description = match loading {
            Phase::Shown => "Loading kubeconfig sources.".to_owned(),
            Phase::Waiting => String::new(),
            Phase::Ready => description,
        };
        let reason = |element: Observed, unavailable: Option<&'static str>| -> Observed {
            match unavailable {
                Some(reason) => element
                    .aria_description(reason)
                    .opacity(0.5)
                    .tooltip(move |window, cx| Tooltip::new(reason).build(window, cx)),
                None => element,
            }
        };
        // A Save that cannot run does not answer the pointer. `reason` dims the
        // unavailable one, and a disabled `button` would dim it twice.
        let save = if edits_disabled {
            inert_button(Variant::Outline, 24.)
        } else {
            button(Variant::Outline, 24., false)
        };
        let save = reason(
            save.id("kubeconfig-env-save")
                .test_support()
                .aria_label("Save")
                .child("Save"),
            source_edits,
        )
        .when(!edits_disabled, |save| {
            save.on_click(cx.listener(|this, _, window, cx| this.save_env_var(window, cx)))
        });
        let reset = reason(
            div()
                .id("kubeconfig-env-reset")
                .test_support()
                .aria_label("Reset kubeconfig env var")
                .child(ui::ghost_icon("rotate-ccw", 24., 14.)),
            source_edits,
        )
        .when(!edits_disabled, |reset| {
            reset.on_click(cx.listener(|this, _, window, cx| this.reset_env_var(window, cx)))
        });
        let switch = reason(switch("Show kubeconfig source labels", show), source_edits).when(
            !edits_disabled,
            |switch| {
                switch.on_click(
                    cx.listener(|this, _, window, cx| this.toggle_source_labels(window, cx)),
                )
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(settings_row(
                "Active sources",
                description,
                ui::outline_badge(label).into_any_element(),
            ))
            .children(
                state
                    .sources
                    .as_ref()
                    .and_then(|sources| sources.as_ref().ok())
                    .into_iter()
                    .flat_map(|sources| &sources.warnings)
                    .enumerate()
                    .map(|(index, warning)| {
                        ui::xs(format!(
                            "{}{}",
                            warning
                                .path
                                .as_ref()
                                .map_or(String::new(), |path| format!("{path}: ")),
                            warning.message
                        ))
                        .p(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(Tokens::destructive().opacity(0.4))
                        .id(SharedString::from(format!("source-warning:{index}")))
                        .role(gpui_kit::Role::Alert)
                    }),
            )
            .when_some(error, |section, error| {
                section.child(
                    ui::xs(error.clone())
                        .id("kubeconfig-error")
                        .test_support()
                        .aria_label("Kubeconfig sources failed")
                        .aria_description(error)
                        .role(gpui_kit::Role::Alert)
                        .text_color(Tokens::destructive()),
                )
            })
            .child(settings_row(
                "Environment variable",
                "Variable holding kubeconfig paths. Default is read when unset.".into(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().w(px(192.)).child(
                            Input::new(&state.env_var)
                                .id("kubeconfig-env-var")
                                .aria_label("Kubeconfig env var")
                                .disabled(source_edits.is_some())
                                .text_xs()
                                .h(px(32.)),
                        ),
                    )
                    .child(save)
                    .child(reset)
                    .into_any_element(),
            ))
            .child(settings_row(
                "Show source labels",
                "Marks contexts with kubeconfig source they were discovered from.".into(),
                switch.into_any_element(),
            ))
            .child(
                self.added_paths(
                    state
                        .sources
                        .as_ref()
                        .and_then(|sources| sources.as_ref().ok()),
                    remote,
                    cx,
                ),
            )
    }

    /// "Added kubeconfig paths". Local mode adds pasted paths or picked files; remote mode adds
    /// one server path.
    fn added_paths(
        &self,
        sources: Option<&KubeconfigSourcesSummary>,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> Observed {
        let paths = sources.map_or(&[][..], |sources| sources.paths.as_slice());
        let edits_unavailable = self.backend.kubeconfig_source_edits_unavailable();
        let busy = self.settings.source_change.is_some();
        let edits_disabled = edits_unavailable.is_some() || busy;
        let description = if remote {
            "Extra kubeconfig files read from the server filesystem."
        } else {
            "Extra kubeconfig files KubeCove reads beside environment variable."
        };
        let picks_disabled = self.backend.kubeconfig_writes_unavailable().is_some() || busy;
        let pick = (!remote).then(|| {
            button(Variant::Outline, 24., picks_disabled)
                .id("settings-button:Choose files")
                .test_support()
                .aria_label("Choose files")
                .child(ui::icon("plus", 12., Tokens::foreground()))
                .child("Choose files")
                .when(!picks_disabled, |button| {
                    button.on_click(cx.listener(|this, _, window, cx| {
                        this.choose_kubeconfig_files(window, cx);
                    }))
                })
        });
        let draft = if remote {
            let server_path_empty = self.settings.server_path.read(cx).value().trim().is_empty();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mt(px(8.))
                .child(
                    div().flex_1().child(
                        Input::new(&self.settings.server_path)
                            .id("kubeconfig-server-path")
                            .aria_label("Kubeconfig path on server")
                            .disabled(edits_disabled)
                            .text_xs()
                            .h(px(32.)),
                    ),
                )
                .child(
                    button(Variant::Outline, 24., edits_disabled || server_path_empty)
                        .id("settings-button:Add server path")
                        .test_support()
                        .aria_label("Add server path")
                        .child(ui::icon("plus", 12., Tokens::foreground()))
                        .child("Add server path")
                        .when(!edits_disabled && !server_path_empty, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| {
                                this.add_server_path(window, cx);
                            }))
                        }),
                )
                .into_any_element()
        } else {
            div()
                .child(
                    div()
                        .id("kubeconfig-paths-input")
                        .test_support()
                        .mt(px(8.))
                        .child(
                            Textarea::new(&self.settings.pasted_paths)
                                .aria_label("Paste kubeconfig paths")
                                .disabled(edits_unavailable.is_some())
                                .text_xs()
                                .h(px(64.)),
                        ),
                )
                .child(
                    div().flex().justify_end().mt(px(8.)).child(
                        button(
                            Variant::Outline,
                            24.,
                            edits_disabled
                                || self
                                    .settings
                                    .pasted_paths
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .is_empty(),
                        )
                        .id("settings-button:Add pasted paths")
                        .test_support()
                        .aria_label("Add pasted paths")
                        .child(ui::icon("plus", 12., Tokens::foreground()))
                        .child("Add pasted paths")
                        .when(!edits_disabled, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| {
                                this.add_pasted_paths(window, cx);
                            }))
                        }),
                    ),
                )
                .into_any_element()
        };
        div()
            .id("setting-row:Added kubeconfig paths")
            .test_support()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(ui::medium(ui::sm("Added kubeconfig paths")))
                            .child(ui::muted(ui::xs(description))),
                    )
                    .children(pick),
            )
            .children(
                paths.iter().enumerate().map(|(index, entry)| {
                    self.kubeconfig_path_entry(index, entry, paths.len(), cx)
                }),
            )
            .when(paths.is_empty(), |panel| {
                panel.child(
                    ui::muted(ui::xs("No app-added kubeconfig paths."))
                        .mt(px(12.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(Tokens::border())
                        .bg(Tokens::background()),
                )
            })
            .child(draft)
    }
}
