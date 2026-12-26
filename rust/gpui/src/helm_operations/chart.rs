//! Which chart an install or an upgrade uses: the sources approved in this session, a chart and
//! version from one of them, or a packaged chart file. Nothing is fetched before the user asks.

use super::task::HelmTask;
use crate::inspector::request::{Fetch, Query};
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Context, Entity, Window, prelude::*};
use kubecove_lib::models::{
    HelmChartDetails, HelmChartFetchRequest, HelmChartFile, HelmChartSearchRequest,
    HelmChartSearchResult, HelmChartSource, HelmChartSourceApproval, HelmChartSourceKind,
    HelmChartSourceRequest, HelmChartVersion, HelmChartVersionsRequest, redact_sensitive_detail,
};
use std::rc::Rc;

pub(super) struct ChartPicker {
    pub(super) sources: Query<Vec<HelmChartSource>, String>,
    /// The ID of the chosen source.
    pub(super) source: Option<String>,
    pub(super) adding: bool,
    pub(super) source_name: Entity<InputState>,
    pub(super) source_url: Entity<InputState>,
    pub(super) username: Entity<InputState>,
    pub(super) password: Entity<InputState>,
    pub(super) approval: Fetch<()>,
    pub(super) removal: Fetch<()>,
    pub(super) name: Entity<InputState>,
    pub(super) search: Fetch<HelmChartSearchResult>,
    /// The source and the chart name that `versions` belong to.
    listed: Option<(String, String)>,
    pub(super) versions: Fetch<Vec<HelmChartVersion>>,
    pub(super) all_versions: bool,
    pub(super) version: Option<String>,
    /// The fetch, or the file being picked and read.
    pub(super) fetch: Fetch<()>,
    /// The chart this session holds for the review.
    pub(super) held: Option<Rc<HelmChartDetails>>,
}

fn credentials(window: &mut Window, cx: &mut App) -> (Entity<InputState>, Entity<InputState>) {
    (
        cx.new(|cx| InputState::new(window, cx)),
        cx.new(|cx| InputState::new(window, cx).masked(true)),
    )
}

fn text(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

impl ChartPicker {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        let (username, password) = credentials(window, cx);
        Self {
            sources: Query::default(),
            source: None,
            adding: false,
            source_name: cx.new(|cx| InputState::new(window, cx)),
            source_url: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https:// repository or oci:// registry")
            }),
            username,
            password,
            approval: Fetch::Idle,
            removal: Fetch::Idle,
            name: cx.new(|cx| InputState::new(window, cx)),
            search: Fetch::Idle,
            listed: None,
            versions: Fetch::Idle,
            all_versions: false,
            version: None,
            fetch: Fetch::Idle,
            held: None,
        }
    }

    pub(super) fn chosen_source(&self) -> Option<&HelmChartSource> {
        let id = self.source.as_ref()?;
        self.sources.data()?.iter().find(|source| &source.id == id)
    }

    pub(super) fn chart_name(&self, cx: &App) -> String {
        text(&self.name, cx)
    }

    /// The versions belong to the chart that the form names now.
    pub(super) fn listed_now(&self, cx: &App) -> bool {
        self.listed.as_ref().is_some_and(|(source, chart)| {
            self.source.as_ref() == Some(source) && *chart == self.chart_name(cx)
        })
    }

    pub(super) fn approvable(&self, cx: &App) -> bool {
        !text(&self.source_name, cx).is_empty()
            && !text(&self.source_url, cx).is_empty()
            && !self.approval.loading()
    }

    fn drop_versions(&mut self) {
        self.listed = None;
        self.versions = Fetch::Idle;
        self.version = None;
        self.all_versions = false;
    }
}

impl HelmTask {
    pub(super) fn load_sources(&mut self, cx: &mut Context<Self>) {
        let read = self.backend.helm_chart_sources();
        let read = self.timings.measure("list_helm_chart_sources", read);
        let picker = &mut self.form.chart;
        picker.sources.clear_failure();
        picker.sources.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let result = result.map_err(|error| redact_sensitive_detail(&error.message));
                this.form.chart.sources.settle(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn choose_source(&mut self, id: &str, cx: &mut Context<Self>) {
        let picker = &mut self.form.chart;
        if picker.source.as_deref() != Some(id) {
            picker.source = Some(id.to_owned());
            picker.search = Fetch::Idle;
            picker.drop_versions();
            cx.notify();
        }
    }

    pub(super) fn toggle_source_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.form.chart;
        picker.adding = !picker.adding;
        if !picker.adding && !picker.approval.loading() {
            picker.approval = Fetch::Idle;
            (picker.username, picker.password) = credentials(window, cx);
        }
        cx.notify();
    }

    /// Approves the source for this session. The credentials leave the form with the request.
    pub(super) fn approve_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.form.chart;
        if !picker.approvable(cx) {
            return;
        }
        let secret = |input: &Entity<InputState>| {
            Some(input.read(cx).value().to_string()).filter(|value| !value.is_empty())
        };
        let request = HelmChartSourceApproval {
            name: text(&picker.source_name, cx),
            url: text(&picker.source_url, cx),
            username: secret(&picker.username),
            password: secret(&picker.password),
        };
        let with_credentials = request.username.is_some() || request.password.is_some();
        // New inputs, because the undo history of the old ones still holds what was typed.
        (picker.username, picker.password) = credentials(window, cx);
        let call = self.backend.approve_helm_chart_source(request);
        let call = self.timings.measure("approve_helm_chart_source", call);
        self.form.chart.approval = Fetch::start(cx.spawn_in(window, async move |this, cx| {
            let result = call.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(source) => this.source_approved(source, window, cx),
                    Err(error) => {
                        let again = if with_credentials {
                            " Enter the credentials again."
                        } else {
                            ""
                        };
                        let message = redact_sensitive_detail(&error.message);
                        this.form.chart.approval = Fetch::Failed(format!("{message}{again}"));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn source_approved(
        &mut self,
        source: HelmChartSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = source.id.clone();
        let picker = &mut self.form.chart;
        let mut sources = picker.sources.data().cloned().unwrap_or_default();
        match sources.iter_mut().find(|own| own.id == id) {
            Some(own) => *own = source,
            None => sources.push(source),
        }
        picker.sources.settle(Ok(sources));
        picker.approval = Fetch::Idle;
        picker.adding = false;
        for input in [&picker.source_name, &picker.source_url] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.choose_source(&id, cx);
        // The form that had the focus is gone.
        self.focus.focus(window, cx);
    }

    /// Forgets the source and its credentials in the backend.
    pub(super) fn remove_source(&mut self, id: String, cx: &mut Context<Self>) {
        if self.form.chart.removal.loading() {
            return;
        }
        let request = HelmChartSourceRequest {
            source_id: id.clone(),
        };
        let call = self.backend.remove_helm_chart_source(request);
        let call = self.timings.measure("remove_helm_chart_source", call);
        self.form.chart.removal = Fetch::start(cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |this, cx| {
                let picker = &mut this.form.chart;
                match result {
                    Ok(sources) => {
                        picker.removal = Fetch::Idle;
                        picker.sources.settle(Ok(sources));
                        if picker.source.as_ref() == Some(&id) {
                            picker.source = None;
                            picker.search = Fetch::Idle;
                            picker.drop_versions();
                        }
                    }
                    Err(error) => {
                        picker.removal = Fetch::Failed(redact_sensitive_detail(&error.message));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A registry has no chart list, so only a repository is searched.
    pub(super) fn search_charts(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let picker = &self.form.chart;
        let Some(source) = picker
            .chosen_source()
            .filter(|source| source.kind == HelmChartSourceKind::Repository)
        else {
            return;
        };
        let request = HelmChartSearchRequest {
            source_id: source.id.clone(),
            query: picker.chart_name(cx),
        };
        let read = self.backend.search_helm_charts(request);
        let read = self.timings.measure("search_helm_charts", read);
        self.form.chart.search = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.form.chart.search = match result {
                    Ok(found) => Fetch::Ready(found),
                    Err(error) => Fetch::Failed(redact_sensitive_detail(&error.message)),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Takes a search result as the chart and lists its versions.
    pub(super) fn choose_chart(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = &mut self.form.chart;
        picker.search = Fetch::Idle;
        picker
            .name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.focus.focus(window, cx);
        self.load_versions(window, cx);
    }

    pub(super) fn load_versions(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.form.chart;
        let chart = picker.chart_name(cx);
        let Some(source_id) = picker.source.clone().filter(|_| !chart.is_empty()) else {
            return;
        };
        picker.drop_versions();
        picker.listed = Some((source_id.clone(), chart.clone()));
        let read = self
            .backend
            .helm_chart_versions(HelmChartVersionsRequest { source_id, chart });
        let read = self.timings.measure("list_helm_chart_versions", read);
        self.form.chart.versions = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.form.chart.versions = match result {
                    Ok(versions) => Fetch::Ready(versions),
                    Err(error) => Fetch::Failed(redact_sensitive_detail(&error.message)),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn fetch_chart(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let picker = &self.form.chart;
        if !picker.listed_now(cx) {
            return;
        }
        let (Some((source_id, chart)), Some(version)) =
            (picker.listed.clone(), picker.version.clone())
        else {
            return;
        };
        let read = self.backend.fetch_helm_chart(HelmChartFetchRequest {
            source_id,
            chart,
            version,
        });
        let read = self.timings.measure("fetch_helm_chart", read);
        self.form.chart.fetch = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await.map(Some).map_err(|error| error.message);
            let _ = this.update(cx, |this, cx| this.chart_fetched(result, cx));
        }));
        cx.notify();
    }

    /// The backend opens the native dialog on this machine and reads only the picked file.
    pub(super) fn pick_chart_file(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // A second dialog would open over the first.
        if self.form.chart.fetch.loading() {
            return;
        }
        let picked = self.backend.pick_helm_chart();
        self.form.chart.fetch = Fetch::start(cx.spawn(async move |this, cx| {
            let result = match picked.await {
                Ok(Some(file)) => {
                    let Ok(read) = this.update(cx, |this, _| this.read_chart_file(file)) else {
                        return;
                    };
                    read.await.map(Some)
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let result = result.map_err(|error| error.message);
            let _ = this.update(cx, |this, cx| this.chart_fetched(result, cx));
        }));
        cx.notify();
    }

    fn read_chart_file(&self, file: HelmChartFile) -> crate::backend::Read<HelmChartDetails> {
        let read = self.backend.load_helm_chart_file(file);
        self.timings.measure("load_helm_chart_file", read)
    }

    /// `None` when the user closed the file dialog. The chart from before stays then, and it stays
    /// after a failure too, under the failure's message.
    fn chart_fetched(
        &mut self,
        result: Result<Option<HelmChartDetails>, String>,
        cx: &mut Context<Self>,
    ) {
        let form = &mut self.form;
        form.chart.fetch = match result {
            Ok(chart) => {
                if let Some(chart) = chart {
                    form.chart.held = Some(Rc::new(chart));
                    form.values_error = None;
                }
                Fetch::Idle
            }
            Err(message) => Fetch::Failed(redact_sensitive_detail(&message)),
        };
        cx.notify();
    }
}
