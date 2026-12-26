//! The chart fields of the install and upgrade forms.

use super::parts::{
    alert, column, disclosure, field, group, list, loading, note, press, radio, row, warning, wrap,
};
use super::task::HelmTask;
use crate::inspector::controls::Variant;
use crate::inspector::request::Fetch;
use crate::targets::TestSupportExt;
use crate::theme::MONO;
use crate::ui;
use gpui_kit::component::input::Input;
use gpui_kit::{AnyElement, Context, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{HelmChartDetails, HelmChartSourceKind, HelmChartVersion};

/// A repository can list hundreds of versions. The newest ones come first.
const VERSIONS: usize = 12;
const FOUND: usize = 8;

impl HelmTask {
    pub(super) fn chart_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let picker = &self.form.chart;
        let picking = picker.fetch.loading();
        let mut body = vec![self.source_list(cx)];
        body.push(
            wrap(vec![
                disclosure(
                    "helm-add-source",
                    "Add chart source",
                    "Add chart source",
                    picker.adding,
                    cx,
                    Self::toggle_source_form,
                ),
                press(
                    "helm-chart-file",
                    "Choose chart file",
                    Variant::Outline,
                    24.,
                    !picking,
                    cx,
                    Self::pick_chart_file,
                ),
            ])
            .into_any_element(),
        );
        if picker.adding {
            body.push(self.source_form(cx));
        }
        if picker.chosen_source().is_some() {
            body.push(self.chart_from_source(cx));
        }
        if picking {
            body.push(loading("helm-chart-loading", "Reading the chart"));
        }
        body.extend(
            picker
                .fetch
                .failure()
                .map(|error| alert("helm-chart-error", error.to_owned())),
        );
        body.extend(picker.held.as_deref().map(held_chart));
        column(10.).children(body).into_any_element()
    }

    fn source_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let picker = &self.form.chart;
        let mut body = Vec::new();
        if let Some(error) = picker.sources.failure() {
            body.push(alert(
                "helm-sources-error",
                format!("Chart sources unavailable: {error}"),
            ));
            body.push(press(
                "helm-sources-retry",
                "Try again",
                Variant::Outline,
                24.,
                !picker.sources.fetching(),
                cx,
                |this, _, cx| this.load_sources(cx),
            ));
        }
        if picker.sources.pending() {
            body.push(loading("helm-sources-loading", "Reading chart sources"));
        }
        let sources = picker.sources.data().map_or(&[][..], Vec::as_slice);
        if picker.sources.data().is_some() && sources.is_empty() {
            body.push(note(
                "helm-sources-empty",
                "No chart source is approved in this session. Add one, or choose a chart file.",
            ));
        }
        for source in sources {
            let (id, remove) = (source.id.clone(), source.id.clone());
            let credentials = if source.has_credentials {
                ", with credentials"
            } else {
                ""
            };
            let choose = radio(
                format!("helm-source:{}", source.id),
                source.name.clone(),
                Some(format!("{}{credentials}", source.url)),
                picker.source.as_ref() == Some(&source.id),
                cx,
                move |this, _, cx| this.choose_source(&id, cx),
            );
            let remove = press(
                format!("helm-source-remove:{}", source.id),
                format!("Remove source {}", source.name),
                Variant::Ghost,
                24.,
                !picker.removal.loading(),
                cx,
                move |this, window, cx| {
                    this.focus.focus(window, cx);
                    this.remove_source(remove.clone(), cx);
                },
            );
            body.push(wrap(vec![choose, remove]).into_any_element());
        }
        body.extend(
            picker
                .removal
                .failure()
                .map(|error| alert("helm-source-remove-error", error.to_owned())),
        );
        column(6.)
            .child(ui::medium(ui::xs("Chart source")))
            .child(
                column(6.)
                    .children(body)
                    .id("helm-sources")
                    .test_support()
                    .role(Role::RadioGroup)
                    .aria_label("Chart source"),
            )
            .into_any_element()
    }

    /// The chart and its version, from the chosen source.
    fn chart_from_source(&self, cx: &mut Context<Self>) -> AnyElement {
        let picker = &self.form.chart;
        let named = !picker.chart_name(cx).is_empty();
        let mut buttons = Vec::new();
        let repository = picker
            .chosen_source()
            .is_some_and(|source| source.kind == HelmChartSourceKind::Repository);
        if repository {
            buttons.push(press(
                "helm-chart-search",
                "Search charts",
                Variant::Outline,
                28.,
                true,
                cx,
                Self::search_charts,
            ));
        }
        buttons.push(press(
            "helm-load-versions",
            "Load versions",
            Variant::Outline,
            28.,
            named,
            cx,
            Self::load_versions,
        ));
        let mut body = vec![
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(px(8.))
                .child(
                    field(
                        "Chart name",
                        Input::new(&picker.name)
                            .id("helm-chart-name")
                            .aria_label("Chart name"),
                    )
                    .flex_1()
                    .min_w(px(200.)),
                )
                .child(wrap(buttons))
                .into_any_element(),
        ];
        if !repository {
            body.push(note(
                "helm-registry-note",
                "A registry has no chart list. Enter the chart name.",
            ));
        }
        body.extend(self.search_results(cx));
        body.extend(self.version_list(cx));
        column(8.).children(body).into_any_element()
    }

    fn search_results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = match &self.form.chart.search {
            Fetch::Idle => return None,
            Fetch::Loading { .. } => {
                return Some(loading("helm-search-loading", "Searching charts"));
            }
            Fetch::Failed(error) => return Some(alert("helm-search-error", error.clone())),
            Fetch::Ready(found) => found,
        };
        if found.charts.is_empty() {
            return Some(note("helm-search-empty", "No chart matches."));
        }
        let shown = found.charts.len().min(FOUND);
        let mut rows: Vec<_> = found.charts[..shown]
            .iter()
            .enumerate()
            .map(|(index, chart)| {
                let name = chart.name.clone();
                let mut details = vec![format!("Latest {}", chart.latest_version)];
                details.extend(chart.deprecated.then(|| "deprecated".to_owned()));
                details.extend(chart.description.clone());
                row(
                    index == 0,
                    None,
                    format!("helm-found:{}", chart.name).into(),
                    chart.name.clone(),
                    None,
                    vec![
                        note(
                            format!("helm-found-details:{}", chart.name),
                            details.join(", "),
                        ),
                        div()
                            .flex()
                            .child(press(
                                format!("helm-found-use:{}", chart.name),
                                format!("Use {}", chart.name),
                                Variant::Outline,
                                24.,
                                true,
                                cx,
                                move |this, window, cx| {
                                    this.choose_chart(name.clone(), window, cx);
                                },
                            ))
                            .into_any_element(),
                    ],
                )
            })
            .collect();
        if found.total > shown {
            rows.push(
                div()
                    .p(px(10.))
                    .child(note(
                        "helm-search-more",
                        format!(
                            "{shown} of {} charts shown. Enter more of the name to narrow the search.",
                            found.total
                        ),
                    ))
                    .into_any_element(),
            );
        }
        Some(list(rows))
    }

    fn version_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = &self.form.chart;
        if !picker.listed_now(cx) {
            return None;
        }
        let versions = match &picker.versions {
            Fetch::Idle => return None,
            Fetch::Loading { .. } => {
                return Some(loading("helm-versions-loading", "Reading versions"));
            }
            Fetch::Failed(error) => return Some(alert("helm-versions-error", error.clone())),
            Fetch::Ready(versions) => versions,
        };
        if versions.is_empty() {
            return Some(note(
                "helm-versions-empty",
                "The source has no version of this chart.",
            ));
        }
        let shown = if picker.all_versions {
            versions.len()
        } else {
            versions.len().min(VERSIONS)
        };
        let choices = versions[..shown]
            .iter()
            .map(|version| {
                let value = version.version.clone();
                radio(
                    format!("helm-version:{}", version.version),
                    version.version.clone(),
                    version_detail(version),
                    picker.version.as_ref() == Some(&version.version),
                    cx,
                    move |this, _, cx| {
                        this.form.chart.version = Some(value.clone());
                        cx.notify();
                    },
                )
            })
            .collect();
        let mut buttons = Vec::new();
        if shown < versions.len() {
            buttons.push(press(
                "helm-all-versions",
                format!("Show all {} versions", versions.len()),
                Variant::Ghost,
                28.,
                true,
                cx,
                |this, _, cx| {
                    this.form.chart.all_versions = true;
                    cx.notify();
                },
            ));
        }
        buttons.push(press(
            "helm-fetch-chart",
            "Fetch chart",
            Variant::Outline,
            28.,
            picker.version.is_some(),
            cx,
            Self::fetch_chart,
        ));
        Some(
            column(8.)
                .child(
                    wrap(choices)
                        .items_start()
                        .id("helm-versions")
                        .test_support()
                        .role(Role::RadioGroup)
                        .aria_label("Version"),
                )
                .child(wrap(buttons))
                .into_any_element(),
        )
    }
}

fn version_detail(version: &HelmChartVersion) -> Option<String> {
    let app = version.app_version.as_ref();
    let mut details: Vec<_> = app.map(|app| format!("App {app}")).into_iter().collect();
    details.extend(version.deprecated.then(|| "Deprecated".to_owned()));
    (!details.is_empty()).then(|| details.join(", "))
}

/// The chart that the review will use, with what makes it different from a plain one.
fn held_chart(chart: &HelmChartDetails) -> AnyElement {
    let name = format!("{} {}", chart.chart.name, chart.chart.version);
    let digest = format!("sha256:{}", chart.digest);
    let mut body = vec![
        ui::medium(ui::sm(name.clone()))
            .id("helm-chart-title")
            .test_support()
            .aria_label(name.clone())
            .into_any_element(),
        ui::muted(ui::xs(digest.clone()))
            .font_family(MONO)
            .id("helm-chart-digest")
            .test_support()
            .aria_label(digest.clone())
            .into_any_element(),
        note("helm-chart-origin", format!("From {}", chart.origin)),
    ];
    body.extend(
        chart
            .description
            .clone()
            .map(|text| note("helm-chart-description", text)),
    );
    let mut warnings: Vec<String> = Vec::new();
    if !chart.digest_verified {
        warnings.push("The source published no digest to compare this chart with.".into());
    }
    if chart.deprecated {
        warnings.push("This chart is deprecated.".into());
    }
    let missing: Vec<_> = chart
        .dependencies
        .iter()
        .filter(|dependency| dependency.missing)
        .map(|dependency| dependency.name.as_str())
        .collect();
    if !missing.is_empty() {
        warnings.push(format!(
            "Not packaged with the chart: {}. KubeCove does not fetch dependencies.",
            missing.join(", ")
        ));
    }
    body.extend(
        warnings
            .into_iter()
            .enumerate()
            .map(|(index, text)| warning(format!("helm-chart-warning:{index}"), text)),
    );
    let mut facts: Vec<String> = Vec::new();
    facts.extend(
        chart
            .kube_version
            .as_ref()
            .map(|version| format!("Needs Kubernetes {version}.")),
    );
    if chart.uses_lookup {
        facts.push("Its templates read the cluster with your permissions.".into());
    }
    if !chart.has_schema {
        facts.push("It has no schema to check values with.".into());
    }
    if !facts.is_empty() {
        body.push(note("helm-chart-facts", facts.join(" ")));
    }
    ui::panel()
        .p(px(10.))
        .child(group(
            SharedString::from("helm-chart"),
            "Selected chart",
            &[name, digest],
            body,
        ))
        .into_any_element()
}
