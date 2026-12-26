//! "Change source" in the details of a live object: which source owns it, and the ways to change
//! it (ADR 0047). `KubeCove` never picks one of several owners. `ManifestOwner.svelte`.
//!
//! The lookup reads the cluster, so it runs only when the user asks. The state belongs to the open
//! detail, so closing it or opening another object drops the answer and cancels the read.

use super::controls::{Variant, button};
use super::delivery_trace::{object_resource, opened_uid};
use super::delivery_ui as dui;
use super::detail::{Detail, DetailTab, ResourceDetail};
use super::helm_page::HelmTarget;
use super::request::Fetch;
use super::{Inspector, PageDestination, area, surface};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};
use kubecove_lib::commands::builtin_kinds::BUILTIN_KINDS;
use kubecove_lib::models::{
    AppError, DeliveryObjectRef, ManifestEditRoute, ManifestEditRouteKind, ManifestEvidenceBasis,
    ManifestOwnerCandidate, ManifestOwnerDecision, ManifestOwnerKind, ManifestOwnerRequest,
    ManifestOwnership, PlanItemOrigin, PlanObjectRef, PlanSelectedObject, ResourceSummary,
};

pub(super) struct ManifestOwner {
    context: String,
    object: PlanSelectedObject,
    /// The manifest project that was part of the lookup.
    project: Option<String>,
    /// Idle while the section is closed.
    read: Fetch<ManifestOwnership, AppError>,
}

/// Where a route leads.
#[derive(Clone)]
enum Destination {
    /// The Manifests page, at a file when one is known.
    Draft(Option<(String, Option<u32>)>),
    Resource(Box<ResourceSummary>),
    Helm(HelmTarget),
    Yaml,
}

impl ManifestOwner {
    /// `None` without a UID or an API version, because then no exact object is known.
    pub(super) fn new(detail: &ResourceDetail) -> Option<Self> {
        let summary = &detail.data.summary;
        let api_version = summary.api_version.clone().or_else(|| {
            let mut kinds = BUILTIN_KINDS.iter();
            Some(kinds.find(|kind| kind.kind == summary.kind)?.api_version())
        })?;
        Some(Self {
            context: summary.cluster.clone(),
            object: PlanSelectedObject {
                object: PlanObjectRef {
                    api_version,
                    kind: summary.kind.clone(),
                    namespace: summary.namespace.clone(),
                    name: summary.name.clone(),
                },
                uid: opened_uid(detail)?,
            },
            project: None,
            read: Fetch::Idle,
        })
    }

    /// `None` when `KubeCove` has no page for the route.
    fn destination(
        &self,
        route: &ManifestEditRoute,
        ownership: &ManifestOwnership,
    ) -> Option<Destination> {
        if route.kind == ManifestEditRouteKind::OwningSource && route.target.is_none() {
            // The backend has no object for a plain Helm release, but the Helm page shows it.
            return Some(Destination::Helm(release(&self.context, ownership)?));
        }
        if !route.available {
            return None;
        }
        Some(match route.kind {
            ManifestEditRouteKind::LocalDraft => {
                let source = route.source.as_ref();
                Destination::Draft(source.map(|source| (source.path.clone(), source.line)))
            }
            ManifestEditRouteKind::LiveChange => Destination::Yaml,
            ManifestEditRouteKind::OwningSource => {
                let target = route.target.as_ref()?;
                Destination::Resource(Box::new(object_resource(&DeliveryObjectRef {
                    cluster: self.context.clone(),
                    api_version: Some(target.api_version.clone()),
                    kind: target.kind.clone(),
                    namespace: target.namespace.clone(),
                    name: target.name.clone(),
                    uid: None,
                })?))
            }
        })
    }
}

/// The only Helm release that owns the object.
fn release(context: &str, ownership: &ManifestOwnership) -> Option<HelmTarget> {
    let [owner] = ownership.candidates.as_slice() else {
        return None;
    };
    if ownership.decision != ManifestOwnerDecision::Decided {
        return None;
    }
    let (namespace, name) = owner.release.as_deref()?.split_once('/')?;
    Some(HelmTarget {
        context: context.to_owned(),
        name: name.to_owned(),
        namespace: Some(namespace.to_owned()),
    })
}

impl Inspector {
    fn manifest_owner(&mut self) -> Option<&mut ManifestOwner> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.manifest_owner.as_mut(),
            _ => None,
        }
    }

    fn find_manifest_owner(&mut self, cx: &mut Context<Self>) {
        let files = self.manifest_projects.files().to_vec();
        let project = self.manifest_projects.label().map(str::to_owned);
        let Some(owner) = self.manifest_owner() else {
            return;
        };
        if owner.read.loading() {
            return;
        }
        owner.project = project;
        let request = ManifestOwnerRequest {
            cluster_context: owner.context.clone(),
            object: owner.object.clone(),
            field: None,
            files,
            kubeconfig_env_var: None,
        };
        let read = self.timings.measure(
            "resolve_manifest_owner",
            self.backend.resolve_manifest_owner(request),
        );
        // The detail owns this read, so it only settles the object it was started for.
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(owner) = this.manifest_owner() {
                    owner.read = match result {
                        Ok(ownership) => Fetch::Ready(ownership),
                        Err(error) => Fetch::Failed(error),
                    };
                }
                cx.notify();
            });
        });
        if let Some(owner) = self.manifest_owner() {
            owner.read = Fetch::start(task);
        }
        cx.notify();
    }

    fn close_manifest_owner(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = self.manifest_owner() {
            owner.read = Fetch::Idle;
            cx.notify();
        }
    }

    fn follow_manifest_route(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            Destination::Draft(source) => self.open_manifest_draft(source, window, cx),
            Destination::Resource(resource) => self.open_resource_on(*resource, None, window, cx),
            Destination::Helm(target) => {
                self.navigate_page(PageDestination::HelmRelease(target), cx);
            }
            Destination::Yaml => {
                self.close_manifest_owner(cx);
                self.set_tab(DetailTab::Yaml, window, cx);
            }
        }
    }

    /// The button at the top of the Details tab, or the answer once it was pressed. `None` for an
    /// object without an exact identity.
    pub(super) fn manifest_owner_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let owner = detail.manifest_owner.as_ref()?;
        if matches!(owner.read, Fetch::Idle) {
            let find = control(
                "manifest-owner-find",
                "Change source",
                false,
                |this, cx| this.find_manifest_owner(cx),
                cx,
            );
            return Some(div().flex().child(find).into_any_element());
        }
        let about = match &owner.project {
            Some(project) => format!("Compared with the open project {project}."),
            None => "No manifest project is open, so only the live object is evidence.".to_owned(),
        };
        let body = div().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::muted(ui::xs(about)).flex_1().min_w(px(200.)))
                .child(control(
                    "manifest-owner-again",
                    "Check again",
                    owner.read.loading(),
                    |this, cx| this.find_manifest_owner(cx),
                    cx,
                ))
                .child(control(
                    "manifest-owner-close",
                    "Close change source",
                    false,
                    |this, cx| this.close_manifest_owner(cx),
                    cx,
                )),
        );
        let loading = self.loading.phase("manifest-owner", owner.read.loading());
        let body = match (surface::pending_slot(loading), &owner.read) {
            (Some(slot), _) => body.child(slot),
            (None, Fetch::Ready(ownership)) => body.children(answer(owner, ownership, cx)),
            (None, Fetch::Failed(error)) => body.child(surface::failed(
                "Could not look for the source",
                error.message.clone(),
            )),
            (None, Fetch::Idle | Fetch::Loading { .. }) => body,
        };
        Some(area::section("Change source", body))
    }
}

fn control(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    act: fn(&mut Inspector, &mut Context<Inspector>),
    cx: &mut Context<Inspector>,
) -> AnyElement {
    button(Variant::Outline, 24., disabled)
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(if id == "manifest-owner-close" {
            "Close"
        } else {
            label
        })
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| act(this, cx)))
        })
        .a11y_disabled(disabled)
        .into_any_element()
}

/// The decision, every candidate with its evidence, what is not known, and the ways to go on.
fn answer(
    owner: &ManifestOwner,
    ownership: &ManifestOwnership,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let (id, text) = match (ownership.decision, ownership.candidates.first()) {
        (ManifestOwnerDecision::Decided, Some(only)) => (
            "decided",
            format!("Change this in {}.", candidate_name(only)),
        ),
        (ManifestOwnerDecision::Ambiguous, _) => {
            ("ambiguous", "Several sources claim this object.".to_owned())
        }
        _ => ("unknown", "No source found.".to_owned()),
    };
    let mut children = vec![
        ui::medium(ui::xs(text.clone()))
            .id(SharedString::from(format!("manifest-owner:{id}")))
            .test_support()
            .role(gpui_kit::Role::Status)
            .aria_label(text)
            .into_any_element(),
    ];
    if ownership.decision == ManifestOwnerDecision::Ambiguous {
        let kept = "KubeCove does not choose one for you. Your draft is kept.";
        children.push(ui::muted(ui::xs(kept)).into_any_element());
    }
    let candidates = ownership.candidates.iter().enumerate();
    children.extend(candidates.map(|(index, item)| candidate(index, item)));
    children.extend(ownership.gaps.iter().enumerate().map(|(index, gap)| {
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .id(SharedString::from(format!("manifest-owner-gap:{index}")))
            .test_support()
            .aria_label(gap.clone())
            .child(dui::tinted_badge(Tone::Warning, "Not known"))
            .child(ui::xs(gap.clone()).flex_1().min_w_0())
            .into_any_element()
    }));
    children.extend(ownership.routes.iter().map(|route| {
        let destination = owner.destination(route, ownership);
        route_row(route, destination, cx).into_any_element()
    }));
    children
}

fn place(origin: &PlanItemOrigin) -> String {
    match origin.line {
        Some(line) => format!("{}:{line}", origin.path),
        None => origin.path.clone(),
    }
}

fn candidate_name(item: &ManifestOwnerCandidate) -> String {
    const UNNAMED: &str = "not named";
    let controller = item.controller.as_ref();
    let name = controller.map_or(UNNAMED, |controller| &controller.name);
    let path = item.source.as_ref().map(|source| source.path.as_str());
    match item.kind {
        ManifestOwnerKind::ArgoSource => format!("Argo CD Application {name}"),
        ManifestOwnerKind::FluxSource => {
            let kind = controller.map_or("source", |controller| &controller.kind);
            format!("Flux {kind} {name}")
        }
        ManifestOwnerKind::HelmValue => {
            format!(
                "Helm release {}",
                item.release.as_deref().unwrap_or(UNNAMED)
            )
        }
        ManifestOwnerKind::KustomizeOverlay => {
            let directory = path.and_then(|path| Some(path.rsplit_once('/')?.0));
            format!("Overlay {}", directory.unwrap_or("project root"))
        }
        ManifestOwnerKind::StandaloneManifest => {
            format!("Manifest {}", path.unwrap_or("not in the open project"))
        }
    }
}

fn candidate(index: usize, item: &ManifestOwnerCandidate) -> AnyElement {
    let name = candidate_name(item);
    let source = item.source.as_ref().map(place);
    let evidence: Vec<String> = item
        .evidence
        .iter()
        .map(|evidence| {
            let basis = match evidence.basis {
                ManifestEvidenceBasis::LiveMetadata => "Live object",
                ManifestEvidenceBasis::FieldManager => "Last writer",
                ManifestEvidenceBasis::ProjectFile => "Open project",
            };
            let mut line = format!("{basis}: {}", evidence.detail);
            let origin = evidence.origin.as_ref().map(place);
            for at in evidence.field.iter().chain(&origin) {
                line.push(' ');
                line.push_str(at);
            }
            line
        })
        .collect();
    ui::panel()
        .id(SharedString::from(format!(
            "manifest-owner-candidate:{index}"
        )))
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(name.clone())
        .aria_description(evidence.join("\n"))
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(8.))
        .child(ui::medium(ui::xs(name)))
        .children(source.map(|source| ui::muted(ui::xs(source))))
        .children(evidence.into_iter().map(ui::xs))
        .into_any_element()
}

fn route_row(
    route: &ManifestEditRoute,
    destination: Option<Destination>,
    cx: &mut Context<Inspector>,
) -> Div {
    let (id, label) = match route.kind {
        ManifestEditRouteKind::LocalDraft => ("localDraft", "Edit local draft"),
        ManifestEditRouteKind::OwningSource => ("owningSource", "Open source"),
        ManifestEditRouteKind::LiveChange => ("liveChange", "Change live object"),
    };
    // A reason for a missing route does not hold when the Helm page can open it.
    let reason = match (&route.reason, &destination) {
        (Some(reason), Some(_)) => route.available.then(|| reason.clone()),
        (Some(reason), None) => Some(reason.clone()),
        (None, None) => Some("KubeCove has no page for this source.".to_owned()),
        (None, Some(_)) => None,
    };
    let disabled = destination.is_none();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .pt(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(
            button(Variant::Outline, 24., disabled)
                .id(SharedString::from(format!("manifest-route:{id}")))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .when_some(reason.clone(), |button, reason| {
                    button.aria_description(reason)
                })
                .child(label)
                .when_some(destination, |button, destination| {
                    button.on_click(cx.listener(move |this, _, window, cx| {
                        this.follow_manifest_route(destination.clone(), window, cx);
                    }))
                })
                .a11y_disabled(disabled),
        )
        .children(reason.map(|reason| ui::muted(ui::xs(reason)).flex_1().min_w(px(200.))))
}
