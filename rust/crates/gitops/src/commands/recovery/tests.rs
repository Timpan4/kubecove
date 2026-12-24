//! Failure modes covered: a status from before the request read as its result, a finished
//! operation read as a recovered workload, and a gap read as either.
mod argo;
mod flux;
mod live;
mod reviewed;

use super::controller::Controller;
use super::*;
use crate::models::{
    DeliveryProvider, DeliveryRollout, RecoveryOperationMark, RecoveryStageKind as Kind,
    RecoveryStageState as Stage, RecoveryWorkloadMark,
};
use kube::api::DynamicObject;
use serde_json::{Value, json};

const CLUSTER: &str = "prod-cluster";
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// Three request tokens, or operation starts, in order.
const T0: &str = "2026-12-23T09:00:00Z";
const T1: &str = "2026-12-23T10:00:00Z";
const T2: &str = "2026-12-23T11:00:00Z";

fn target(kind: &str) -> RecoveryTarget {
    let (api_version, namespace) = match kind {
        "Application" => ("argoproj.io/v1alpha1", "argocd"),
        "Kustomization" => ("kustomize.toolkit.fluxcd.io/v1", "flux-system"),
        "HelmRelease" => ("helm.toolkit.fluxcd.io/v2", "flux-system"),
        _ => ("source.toolkit.fluxcd.io/v1", "flux-system"),
    };
    RecoveryTarget {
        api_version: api_version.into(),
        kind: kind.into(),
        namespace: namespace.into(),
        name: "shop".into(),
        uid: "controller-uid".into(),
    }
}

fn deployment() -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: CLUSTER.into(),
        api_version: Some("apps/v1".into()),
        kind: "Deployment".into(),
        namespace: Some("prod".into()),
        name: "api".into(),
        uid: Some("deploy-uid".into()),
    }
}

/// A request for `kind` whose snapshot last handled `T0` and applied `A`.
fn request(action: RecoveryAction, kind: &str) -> RecoveryRequest {
    let target = target(kind);
    RecoveryRequest {
        action,
        snapshot: RecoverySnapshot {
            read_at: T1.into(),
            provider: if kind == "Application" {
                DeliveryProvider::Argo
            } else {
                DeliveryProvider::Flux
            },
            controller: controller::reference(CLUSTER, &target),
            resource_version: "10".into(),
            generation: Some(2),
            observed_generation: Some(2),
            operation: RecoveryOperationMark {
                id: Some(T0.into()),
                phase: None,
            },
            reconciled_at: Some(T0.into()),
            applied_revisions: vec![A.into()],
            workloads: Vec::new(),
            gaps: Vec::new(),
        },
        submitted_at: T1.into(),
        request_token: (kind != "Application").then(|| T1.into()),
        submission_unconfirmed: false,
        reviewed_sync: None,
        intended_revisions: vec![B.into()],
        workload: None,
        target,
    }
}

fn dynamic(object: Value) -> DynamicObject {
    serde_json::from_value(object).expect("object")
}

/// The four stages that the controller's object decides, with their messages.
fn judged(controller: &Controller, request: &RecoveryRequest) -> [RecoveryStage; 4] {
    let operation = controller.operation(request);
    let stages = [
        operation.accepted,
        operation.acknowledged,
        operation.finished,
        operation.revision,
    ];
    let kinds = stages.each_ref().map(|stage| stage.kind);
    assert_eq!(
        kinds,
        [
            Kind::Accepted,
            Kind::Acknowledged,
            Kind::Finished,
            Kind::Revision
        ]
    );
    stages
}

fn states(stages: &[RecoveryStage; 4]) -> [Stage; 4] {
    stages.each_ref().map(|stage| stage.state)
}

#[test]
fn a_request_must_match_its_snapshot_action_and_context() {
    let valid = request(RecoveryAction::FluxReconcile, "Kustomization");
    assert!(validate_request(CLUSTER, &valid).is_ok());

    let mut other_object = valid.clone();
    other_object.snapshot.controller.uid = Some("other-uid".into());
    let mut no_token = valid.clone();
    no_token.request_token = None;
    let mut other_context = valid.clone();
    other_context.workload = Some(DeliveryObjectRef {
        cluster: "staging".into(),
        ..deployment()
    });
    let mut other_group = valid;
    other_group.target.api_version = "example.com/v1".into();
    for refused in [
        other_object,
        no_token,
        other_context,
        other_group,
        request(RecoveryAction::ArgoSync, "Kustomization"),
        // Its reconcile can write to Git.
        request(RecoveryAction::FluxReconcile, "ImageUpdateAutomation"),
    ] {
        assert!(validate_request(CLUSTER, &refused).is_err(), "{refused:?}");
    }
}

type Revisions = &'static [&'static str];

#[test]
fn revisions_are_compared_source_by_source() {
    let compare = |intended: &[&str], applied: &[&str], before: &[&str]| {
        let owned = |revisions: &[&str]| -> Vec<String> {
            revisions
                .iter()
                .map(|revision| (*revision).to_string())
                .collect()
        };
        super::revision::compare("It", &owned(intended), applied, &owned(before), Vec::new())
    };
    let cases: [(Revisions, Revisions, Revisions, Stage); 10] = [
        (&[A, B], &[A, B], &[], Stage::Confirmed),
        // The same revisions of the wrong sources.
        (&[A, B], &[B, A], &[], Stage::Unknown),
        (&[A, B], &[A, A], &[A, A], Stage::Failed),
        (&[A], &[A, B], &[], Stage::Unknown),
        (&["", B], &[A, B], &[], Stage::Confirmed),
        (&[A, B], &[A, ""], &[], Stage::Unknown),
        (&[B], &[""], &[], Stage::Unknown),
        (&[], &[B], &[], Stage::Confirmed),
        // A branch names no content.
        (&["main"], &[B], &[], Stage::Unknown),
        (&["1.2.3"], &["1.2.3"], &["1.2.2"], Stage::Confirmed),
    ];
    for (intended, applied, before, expected) in cases {
        let stage = compare(intended, applied, before);
        assert_eq!(stage.state, expected, "{intended:?} {applied:?}");
    }
    let named = format!("main@sha1:{B}");
    assert_eq!(compare(&[B], &[&named], &[A]).state, Stage::Confirmed);
    assert_eq!(
        compare(&[A, B], &[A, A], &[A, A]).message,
        "It still has aaaaaaaaaaaa for source 2, not the reviewed bbbbbbbbbbbb."
    );
}

#[test]
fn the_verdict_comes_from_the_deciding_stage() {
    use Stage::{Confirmed, Failed, NotApplicable, Superseded, Unknown, Waiting};
    for (states, expected, decided_by) in [
        ([Confirmed; 5], RecoveryVerdict::Recovered, 4),
        (
            [
                Confirmed,
                Confirmed,
                Confirmed,
                NotApplicable,
                NotApplicable,
            ],
            RecoveryVerdict::Completed,
            2,
        ),
        // Unknown evidence is never a success.
        (
            [Confirmed, Confirmed, Confirmed, Confirmed, Unknown],
            RecoveryVerdict::Unknown,
            4,
        ),
        (
            [Confirmed, Waiting, Waiting, Waiting, Unknown],
            RecoveryVerdict::InProgress,
            1,
        ),
        (
            [Confirmed, Confirmed, Failed, Failed, Unknown],
            RecoveryVerdict::NotRecovered,
            2,
        ),
        (
            [Unknown, Superseded, Unknown, Unknown, Failed],
            RecoveryVerdict::Superseded,
            1,
        ),
    ] {
        let kinds = [
            Kind::Accepted,
            Kind::Acknowledged,
            Kind::Finished,
            Kind::Revision,
            Kind::Workload,
        ];
        let stages: Vec<_> = kinds
            .into_iter()
            .zip(states)
            .enumerate()
            .map(|(index, (kind, state))| stage(kind, state, index.to_string(), Vec::new()))
            .collect();
        assert_eq!(
            conclude(&stages),
            (expected, decided_by.to_string()),
            "{states:?}"
        );
    }
}
