use super::*;
use kubecove_gpui::backend::{INSPECTION_KINDS, ListVersions, Listed, discovered_key, scoped_keys};
use kubecove_lib::models::{ResourceFields, WatchResourceKey, WatchResourceKind};

impl Fixture {
    pub(super) fn resource_fixture(&self, scope: Scope) -> Read<ScopeResult> {
        let Some((fixture, executor)) = self
            .off_thread_reads
            .get()
            .and_then(|(fixture, executor)| Some((fixture.upgrade()?, executor.clone())))
        else {
            return self.build_resource_read(scope);
        };
        // Only the row copy runs in the background. The timed read it returns is
        // awaited by the caller, as before.
        #[allow(clippy::async_yields_async)]
        let read = executor.spawn(async move { fixture.build_resource_read(scope) });
        Box::pin(async move { read.await.await })
    }

    /// Filters and copies the scope's rows, then returns the timed read. A
    /// held context's read answers once the scenario releases it.
    fn build_resource_read(&self, scope: Scope) -> Read<ScopeResult> {
        let held = self
            .held_workspace_context
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(context, _)| *context == scope.context)
            .map(|(_, release)| release.subscribe());
        let read = self.unheld_resource_read(scope);
        match held {
            Some(mut released) => Box::pin(async move {
                let _ = released.wait_for(|released| *released).await;
                read.await
            }),
            None => read,
        }
    }

    fn unheld_resource_read(&self, scope: Scope) -> Read<ScopeResult> {
        let phase = self.shell_read_phase.lock().unwrap().clone();
        if phase == "resources-failed" {
            return Box::pin(async {
                Err(AppError::new(
                    "Scripted resources read failure",
                    AppErrorKind::Cluster,
                ))
            });
        }
        if self.failed_workspace_context.lock().unwrap().as_deref() == Some(&scope.context) {
            return Box::pin(async {
                Err(AppError::new("Context unavailable", AppErrorKind::Cluster))
            });
        }
        if self.live_failed() {
            return Box::pin(async {
                Err(AppError::new(
                    "Scripted reload failure",
                    AppErrorKind::Cluster,
                ))
            });
        }
        // The Deployment list is refused, as `shellScopeRequests` refuses it in the browser mocks.
        let forbidden =
            |kind: &str| phase == "payments-deployments-forbidden" && kind == "Deployment";
        let denied = topology_scale::denied_namespace(&phase, &scope.namespaces);
        let scale = self.scale_graph();
        let scale_rows = scale.iter().flat_map(|graph| &graph.nodes);
        // Cluster-scoped kinds come from `cluster_resources`, as in the native backend.
        // Each context has the exact rows exported by the browser mocks.
        let resources: Vec<_> = self
            .context_resources
            .iter()
            // The scale phases replace every row of the fixture.
            .filter(|_| scale.is_none())
            .chain(scale_rows.map(|node| &node.summary))
            .chain(self.diagnosis_all_details().map(|detail| &detail.summary))
            .chain(self.declared_rows())
            .filter(|row| row.cluster == scope.context)
            // Optional built-ins are fetched separately when selected in the native client.
            .filter(|row| {
                !matches!(
                    row.kind.as_str(),
                    "NetworkPolicy"
                        | "HorizontalPodAutoscaler"
                        | "PodDisruptionBudget"
                        | "ResourceQuota"
                )
            })
            .filter(|row| !CLUSTER_KINDS.contains(&row.kind.as_str()) && !forbidden(&row.kind))
            .filter(|row| !topology_scale::is_refused(denied, &row.kind, row.namespace.as_deref()))
            .filter(|row| {
                scope.namespaces.is_empty()
                    || (row.namespace.as_ref()).is_some_and(|name| scope.namespaces.contains(name))
            })
            .map(|row| {
                ResourceSummary::from(ResourceFields {
                    cluster: scope.context.clone(),
                    ..row.clone().into_fields()
                })
            })
            .collect();
        // Built-in lists always run; custom kinds are listed when present, as in
        // the native backend's presence probe.
        let mut listed: Vec<_> = INSPECTION_KINDS
            .iter()
            .filter(|kind| !forbidden(kind))
            .flat_map(|kind| {
                scoped_keys(
                    &scope.namespaces,
                    WatchResourceKey {
                        resource_kind: WatchResourceKind {
                            kind: (*kind).to_owned(),
                            group: None,
                            version: None,
                            api_version: None,
                            plural: None,
                            namespaced: Some(true),
                        },
                        namespace: None,
                    },
                )
            })
            .filter(|key| {
                let kind = &key.resource_kind.kind;
                !topology_scale::is_refused(denied, kind, key.namespace.as_deref())
            })
            .collect();
        listed.extend(
            self.kinds
                .iter()
                .filter(|kind| resources.iter().any(|row| row.kind == kind.kind))
                .flat_map(|kind| scoped_keys(&scope.namespaces, discovered_key(kind, None))),
        );
        let listed = listed
            .into_iter()
            .map(|key| Listed {
                context: scope.context.clone(),
                key,
            })
            .collect();
        let failed = topology_scale::refused_lists(denied);
        let mut warnings = if phase == "payments-deployments-forbidden" {
            vec!["Deployment: deployments.apps is forbidden".to_owned()]
        } else {
            vec![]
        };
        warnings.extend(failed.iter().map(|list| {
            let namespace = list.namespace.as_deref().unwrap_or_default();
            format!("{} in {namespace}: the list is forbidden", list.kind)
        }));
        let (resources, versions) = self.listed_snapshot(&resources, &scope.namespaces);
        let namespaces = self.namespaces.clone();
        let read = self.timing.read(
            "list_resource_scope",
            &scope.context,
            &scope.namespaces.join(","),
            (namespaces, resources, versions),
        );
        Box::pin(async move {
            let (namespaces, resources, versions) = read.await?;
            Ok(ScopeResult {
                namespaces,
                resources,
                warnings,
                versions,
                listed,
                failed,
            })
        })
    }
    /// The scripted rows and the list version they describe, as one snapshot.
    /// Rows and version are read under separate locks of the live script, and
    /// a script that lands between them on another thread would pair old rows
    /// with a newer version, so the watch would skip that change. Every
    /// replayed live script raises the revision, so an unchanged version
    /// across the reads proves no such script landed between them; otherwise
    /// read again. Health bursts and the shell read phase change rows without
    /// a version, so this check does not cover them.
    fn listed_snapshot(
        &self,
        resources: &[ResourceSummary],
        namespaces: &[String],
    ) -> (Vec<ResourceSummary>, ListVersions) {
        loop {
            let before = self.list_version();
            let rows = self.with_removed_resource(resources.to_vec());
            let versions = self.list_versions(namespaces);
            if self.list_version() == before {
                return (rows, versions);
            }
        }
    }

    /// Applies the scripted cluster changes after a resource was pinned:
    /// a deleted Deployment, or an Ingress served at another API version.
    pub(super) fn with_removed_resource(
        &self,
        resources: Vec<ResourceSummary>,
    ) -> Vec<ResourceSummary> {
        let phase = self.shell_read_phase.lock().unwrap().clone();
        if phase == "overview-many" {
            return resources
                .iter()
                .find(|row| row.name == "operations-crashloop-7f468cd8b8-lab01")
                .map(|template| {
                    (0..=kubecove_gpui::model::PAGE_SIZE)
                        .map(|index| {
                            ResourceSummary::from(ResourceFields {
                                name: format!("overview-finding-{index:03}"),
                                owner_ref: None,
                                ..template.clone().into_fields()
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        self.live_rows(resources)
            .into_iter()
            .filter(|row| {
                !(phase == "payments-api-removed"
                    && row.kind == "Deployment"
                    && row.namespace.as_deref() == Some("payments")
                    && row.name == "payments-api")
            })
            .map(|mut row| {
                if phase == "overview-owner-chain" {
                    let patches: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../../src/lib/tauri-dev-mock-overview.json")).unwrap();
                    if let Some(patch) = patches.iter().find(|patch| patch["kind"] == row.kind && patch["name"] == row.name && patch["namespace"].as_str() == row.namespace.as_deref()) {
                        row.status = patch["status"].as_str().map(str::to_owned);
                        row.ready = patch["ready"].as_str().map(str::to_owned);
                        row.owner_ref = patch["ownerRef"].as_str().map(str::to_owned);
                        row.uid = patch["uid"].as_str().map(str::to_owned);
                        row.controller_owner = serde_json::from_value(patch["controllerOwner"].clone()).unwrap();
                        row.health_assessment = serde_json::from_value(serde_json::json!({
                            "state": "degraded", "completeness": "complete", "winningSources": ["kubernetes"], "reasons": ["Controlled owner-chain failure"], "evidence": []
                        })).unwrap();
                    }
                }
                if phase == "payments-ingress-version-changed"
                    && row.kind == "Ingress"
                    && row.namespace.as_deref() == Some("payments")
                    && row.name == "payments-api"
                {
                    ResourceSummary::from(ResourceFields {
                        api_version: Some("networking.k8s.io/v1beta1".into()),
                        ..row.into_fields()
                    })
                } else {
                    row
                }
            })
            .collect::<Vec<_>>()
    }

    pub(super) fn application_resources_fixture(
        &self,
        app: ArgoApplicationSummary,
    ) -> Read<ScopeResult> {
        let resources = self.resources.clone();
        let namespaces = self.namespaces.clone();
        // delivery_workspace::resources lists each kind once per target namespace
        // and reports each list's version under that list's own watch key.
        let mut targets = app.resource_namespaces;
        if targets.is_empty() {
            targets.extend(app.destination_namespace);
        }
        let versions = if targets.is_empty() {
            self.list_versions(&[])
        } else {
            targets
                .iter()
                .flat_map(|namespace| self.list_versions(std::slice::from_ref(namespace)))
                .collect()
        };
        Box::pin(async move {
            Ok(ScopeResult {
                namespaces,
                resources,
                warnings: vec![],
                versions,
                listed: vec![],
                failed: vec![],
            })
        })
    }

    pub(super) fn cluster_resources_fixture(&self, context: &str) -> Read<ScopeResult> {
        let resources = self
            .resources
            .iter()
            .filter(|row| CLUSTER_KINDS.contains(&row.kind.as_str()))
            .cloned()
            .collect();
        let versions = self.list_versions(&[]);
        let listed = CLUSTER_KINDS
            .iter()
            .map(|kind| Listed {
                context: context.to_owned(),
                key: WatchResourceKey {
                    resource_kind: WatchResourceKind {
                        kind: (*kind).to_owned(),
                        group: None,
                        version: None,
                        api_version: None,
                        plural: None,
                        namespaced: Some(false),
                    },
                    namespace: None,
                },
            })
            .collect();
        Box::pin(async move {
            Ok(ScopeResult {
                namespaces: vec![],
                resources,
                warnings: vec![],
                versions,
                listed,
                failed: vec![],
            })
        })
    }

    pub(super) fn namespace_custom_kinds_fixture(
        &self,
        scope: Scope,
    ) -> Read<Vec<kubecove_lib::models::DiscoveredResourceKind>> {
        let kinds = self
            .kinds
            .iter()
            .filter(|kind| {
                kind.namespaced
                    && self
                        .context_resources
                        .iter()
                        .chain(self.declared_rows())
                        .any(|row| {
                            row.cluster == scope.context
                            && row.kind == kind.kind
                            && row.api_version.as_ref() == Some(&kind.api_version)
                            // A cluster-wide scope has no namespace and reads every namespace.
                            && (scope.namespaces.is_empty()
                                || (row.namespace.as_ref())
                                    .is_some_and(|name| scope.namespaces.contains(name)))
                        })
            })
            .cloned()
            .collect();
        Box::pin(async move { Ok(kinds) })
    }

    pub(super) fn compare_side_fixture(
        &self,
        resource: ResourceSummary,
    ) -> Read<kubecove_lib::models::ResourceCompareSide> {
        let command = "get_resource_compare_side";
        let mut found = self
            .detail_tabs
            .compare_sides
            .iter()
            .find(|side| {
                side.cluster == resource.cluster
                    && side.kind == resource.kind
                    && side.namespace == resource.namespace
                    && side.name == resource.name
            })
            .cloned();
        if *self.shell_read_phase.lock().unwrap() == "comparison-replaced"
            && resource.name == "payments-api-7d9c9b7f8d-k2r9p"
            && let Some(side) = &mut found
        {
            side.uid = "replacement".into();
        }
        let read = self.timing.read(
            command,
            &resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            found,
        );
        self.coverage_read(
            command,
            Box::pin(async move {
                let side = read.await?;
                if resource.kind == "Secret" {
                    return Err(AppError::new(
                        "Secrets cannot be compared",
                        AppErrorKind::Forbidden,
                    ));
                }
                side.ok_or_else(|| {
                    AppError::new("No fixture comparison side", AppErrorKind::NotFound)
                })
            }),
        )
    }

    pub(super) fn details_fixture(&self, resource: ResourceSummary) -> Read<ResourceDetailsFull> {
        let _profile = kubecove_gpui::frame_profile::scope("fixture", "details");
        let found = self
            .details
            .iter()
            .chain(self.diagnosis_all_details())
            .find(|detail| {
                detail.summary.kind == resource.kind
                    && detail.summary.cluster == resource.cluster
                    && detail.summary.name == resource.name
                    && detail.summary.namespace == resource.namespace
            })
            .cloned()
            .or_else(|| {
                self.gitops
                    .application_details(&resource, &self.argo.inventory_mode.lock().unwrap())
                    .map(|details| self.argo_recovery.details(details))
            });
        // Named after the command the native and web clients call for this resource.
        let command = if resource.dynamic == Some(true) {
            "get_dynamic_resource_details"
        } else {
            "get_resource_details"
        };
        // `coverageDetails`: the Pod behind a name changes while a session is open.
        let found = match self.coverage_script().as_str() {
            "pod-gone" if resource.kind == "Pod" => None,
            "pod-replaced" if resource.kind == "Pod" => found.map(|mut detail| {
                detail.summary.uid = Some("mock-replacement-uid".into());
                detail
            }),
            _ => self.rollout_details(&resource).or(found),
        };
        let read = self.timing.read(command, &resource.cluster, "", found);
        self.coverage_read(
            "get_resource_details",
            Box::pin(async move {
                read.await?
                    .ok_or_else(|| AppError::new("No fixture details", AppErrorKind::NotFound))
            }),
        )
    }

    pub(super) fn events_fixture(
        &self,
        resource: ResourceSummary,
    ) -> Read<Vec<ResourceEventSummary>> {
        if let Some(events) = self.scripted_events(&resource) {
            return Box::pin(async move { events });
        }
        let read = |events| {
            let namespace = resource.namespace.as_deref().unwrap_or_default();
            self.timing
                .read("list_resource_events", &resource.cluster, namespace, events)
        };
        if let Some(case) = self.diagnosis_case(&resource) {
            return read(case.events.clone().unwrap_or_default());
        }
        let found = self
            .events
            .iter()
            .find(|row| {
                row.kind == resource.kind
                    && row.name == resource.name
                    && row.namespace == resource.namespace
            })
            .map_or_else(Vec::new, |row| row.events.clone());
        read(found)
    }

    pub(super) fn reveal_secret_fixture(
        &self,
        resource: ResourceSummary,
        key: String,
    ) -> Read<String> {
        let request = serde_json::json!({"clusterContext": resource.cluster, "name": resource.name, "namespace": resource.namespace, "key": key});
        let found = self
            .secret_reveals
            .iter()
            .find(|entry| entry["request"] == request)
            .and_then(|entry| entry["encoded"].as_str())
            .map(str::to_owned);
        Box::pin(async move {
            found.ok_or_else(|| {
                AppError::new("No matching Secret reveal fixture", AppErrorKind::NotFound)
            })
        })
    }
}
