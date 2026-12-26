//! Reads the kinds that the ownership map draws. With a live store, a rebuild
//! lists Pods and the kinds that changed, and takes the other kinds' rows from
//! the store.
use super::{
    builtin_summary::BuiltinSummary,
    topology::TopologyInputResource,
    topology_collection::{
        InputBuilder, TopologyInputCollection, attach_deployment_revision, builtin_inputs,
        list_cluster_with_warnings, list_namespaced_metadata_with_warnings,
        list_namespaced_with_warnings, metadata_inputs, pod_inputs,
    },
    topology_dynamic::{
        DynamicListLimiter, list_crd_definition_inputs, list_dynamic_topology_kind,
    },
    topology_references as references,
};
use crate::commands::helpers::{
    FluxOwnershipIndex, fetch_flux_ownership_index, filter_flux_ownership_index,
    read_flux_ownership_index,
};
use crate::commands::{ClusterLiveStore, ListClient};
use crate::models::{AppError, DiscoveredResourceKind};
use chrono::Utc;
use k8s_openapi::{
    NamespaceResourceScope,
    api::{
        apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet},
        batch::v1::{CronJob, Job},
        core::v1::{ConfigMap, PersistentVolumeClaim, Pod, Secret, Service},
        networking::v1::Ingress,
        storage::v1::StorageClass,
    },
    apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition,
    apimachinery::pkg::apis::meta::v1::ObjectMeta,
};
use rayon::prelude::*;
use std::sync::Arc;

/// The store that keeps rows between maps, and the key of its kubeconfig source.
#[derive(Clone)]
struct SharedRows {
    store: ClusterLiveStore,
    source_key: String,
}

#[derive(Clone)]
pub(super) struct MapReader {
    pub client: ListClient,
    pub cluster_context: String,
    pub namespaces: Vec<String>,
    shared: Option<SharedRows>,
}

impl MapReader {
    pub(super) fn new(client: ListClient, cluster_context: &str, namespaces: &[String]) -> Self {
        Self {
            client,
            cluster_context: cluster_context.to_string(),
            namespaces: namespaces.to_vec(),
            shared: None,
        }
    }

    pub(super) fn sharing_rows(mut self, store: ClusterLiveStore, source_key: String) -> Self {
        self.shared = Some(SharedRows { store, source_key });
        self
    }

    /// The reader a stored load keeps. Without the store, the load does not own its owner.
    fn detached(&self) -> Self {
        Self {
            shared: None,
            ..self.clone()
        }
    }

    async fn rows<K, T, Fut>(
        &self,
        list: impl FnOnce(Self) -> Fut + Send + 'static,
    ) -> Result<Arc<T>, AppError>
    where
        K: k8s_openapi::Resource,
        T: Send + Sync + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let reader = self.detached();
        let Some(SharedRows { store, source_key }) = &self.shared else {
            return list(reader).await.map(Arc::new);
        };
        store
            .builtin_map_rows(
                source_key,
                &self.cluster_context,
                &self.namespaces,
                K::KIND,
                move || list(reader),
            )
            .await
    }

    async fn inputs<K>(
        &self,
        build: fn(&mut InputBuilder<'_>, K) -> TopologyInputResource,
    ) -> Result<Arc<TopologyInputCollection>, AppError>
    where
        K: BuiltinSummary
            + Clone
            + std::fmt::Debug
            + serde::de::DeserializeOwned
            + k8s_openapi::Resource
            + k8s_openapi::Metadata<Ty = ObjectMeta>
            + kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
            + Send
            + Sync
            + 'static,
    {
        self.rows::<K, _, _>(move |reader| async move {
            let (objects, warnings) =
                list_namespaced_with_warnings::<K>(reader.client, &reader.namespaces).await?;
            let mut builder = InputBuilder::new(&reader.cluster_context, Utc::now());
            Ok(TopologyInputCollection {
                resources: objects
                    .into_iter()
                    .map(|object| build(&mut builder, object))
                    .collect(),
                warnings,
            })
        })
        .await
    }

    async fn metadata<K>(&self) -> Result<Arc<TopologyInputCollection>, AppError>
    where
        K: BuiltinSummary
            + Clone
            + std::fmt::Debug
            + serde::de::DeserializeOwned
            + k8s_openapi::Resource
            + kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
            + Send
            + Sync
            + 'static,
    {
        self.rows::<K, _, _>(|reader| async move {
            let (objects, warnings) =
                list_namespaced_metadata_with_warnings::<K>(reader.client, &reader.namespaces)
                    .await?;
            Ok(TopologyInputCollection {
                resources: metadata_inputs(&reader.cluster_context, objects, Utc::now()),
                warnings,
            })
        })
        .await
    }

    async fn services(&self) -> Result<Arc<(Vec<Service>, Vec<String>)>, AppError> {
        self.rows::<Service, _, _>(|reader| async move {
            list_namespaced_with_warnings(reader.client, &reader.namespaces).await
        })
        .await
    }

    pub(super) async fn workloads(&self) -> Result<TopologyInputCollection, AppError> {
        let (deployments, daemonsets, replicasets, statefulsets, cronjobs, jobs, services, pods) =
            futures_util::try_join!(
                self.inputs::<Deployment>(|builder, mut deployment| {
                    let mut input = builder.workload(&mut deployment, |deployment| {
                        deployment.spec.template.spec.as_ref()
                    });
                    attach_deployment_revision(&mut input, &deployment.metadata);
                    input
                }),
                self.inputs::<DaemonSet>(|builder, mut daemonset| {
                    builder.workload(&mut daemonset, |daemonset| {
                        daemonset.spec.template.spec.as_ref()
                    })
                }),
                self.inputs::<ReplicaSet>(|builder, mut replicaset| {
                    let mut input = builder.workload(&mut replicaset, |replicaset| {
                        replicaset.spec.template.as_ref()?.spec.as_ref()
                    });
                    attach_deployment_revision(&mut input, &replicaset.metadata);
                    input
                }),
                self.inputs::<StatefulSet>(|builder, mut statefulset| {
                    builder.workload(&mut statefulset, |statefulset| {
                        statefulset.spec.template.spec.as_ref()
                    })
                }),
                self.inputs::<CronJob>(|builder, mut cronjob| {
                    builder.workload(&mut cronjob, |cronjob| {
                        let job_spec = cronjob.spec.job_template.spec.as_ref()?;
                        job_spec.template.spec.as_ref()
                    })
                }),
                self.inputs::<Job>(|builder, mut job| {
                    builder.workload(&mut job, |job| job.spec.as_ref()?.template.spec.as_ref())
                }),
                self.services(),
                list_namespaced_with_warnings::<Pod>(self.client.clone(), &self.namespaces),
            )?;

        let mut collection = TopologyInputCollection::default();
        for rows in [
            deployments,
            daemonsets,
            replicasets,
            statefulsets,
            cronjobs,
            jobs,
        ] {
            collection.append(rows);
        }
        let (pods, mut pod_warnings) = pods;
        let (services, service_warnings) = &*services;
        let now = Utc::now();
        let inputs = &mut collection.resources;
        let first_pod = inputs.len();
        inputs.par_extend(pod_inputs(
            &self.cluster_context,
            pods,
            now,
            |builder, mut pod| builder.pod(&mut pod),
        ));
        references::services(&mut inputs[first_pod..], services);
        inputs.extend(builtin_inputs(&self.cluster_context, services, now));
        collection.warnings.append(&mut pod_warnings);
        collection.warnings.extend(service_warnings.iter().cloned());
        Ok(collection)
    }

    pub(super) async fn support(&self) -> Result<TopologyInputCollection, AppError> {
        let storage_classes = self.rows::<StorageClass, _, _>(|reader| async move {
            let (objects, warnings) =
                list_cluster_with_warnings::<StorageClass>(reader.client).await?;
            Ok(TopologyInputCollection {
                resources: builtin_inputs(&reader.cluster_context, &objects, Utc::now()),
                warnings,
            })
        });
        let (pvcs, ingresses, configmaps, secrets, storage_classes) = futures_util::try_join!(
            self.inputs::<PersistentVolumeClaim>(|builder, mut pvc| builder.object(&mut pvc)),
            self.inputs::<Ingress>(|builder, mut ingress| builder.object(&mut ingress)),
            self.metadata::<ConfigMap>(),
            self.metadata::<Secret>(),
            storage_classes,
        )?;
        let mut collection = TopologyInputCollection::default();
        for rows in [pvcs, ingresses, configmaps, secrets, storage_classes] {
            collection.append(rows);
        }
        Ok(collection)
    }

    pub(super) async fn definitions(&self) -> Result<Arc<TopologyInputCollection>, AppError> {
        self.rows::<CustomResourceDefinition, _, _>(|reader| async move {
            let mut warnings = Vec::new();
            let resources = list_crd_definition_inputs(
                reader.client,
                &reader.cluster_context,
                &reader.namespaces,
                &mut warnings,
            )
            .await?;
            Ok(TopologyInputCollection {
                resources,
                warnings,
            })
        })
        .await
    }

    pub(super) async fn custom_kind(
        &self,
        kind: DiscoveredResourceKind,
        limiter: DynamicListLimiter,
    ) -> Result<Arc<TopologyInputCollection>, AppError> {
        let reader = self.detached();
        let resource_kind = kind.clone();
        let list = async move {
            let mut warnings = Vec::new();
            let resources = list_dynamic_topology_kind(
                reader.client,
                &reader.cluster_context,
                &resource_kind,
                &reader.namespaces,
                &mut warnings,
                limiter,
            )
            .await?;
            Ok(TopologyInputCollection {
                resources,
                warnings,
            })
        };
        let Some(SharedRows { store, source_key }) = &self.shared else {
            return list.await.map(Arc::new);
        };
        store
            .custom_map_rows(
                source_key,
                &self.cluster_context,
                &self.namespaces,
                &kind,
                || list,
            )
            .await
    }

    pub(super) async fn flux_owners(&self) -> Result<FluxOwnershipIndex, AppError> {
        let client = self.client.client().clone();
        let Some(SharedRows { store, source_key }) = &self.shared else {
            return read_flux_ownership_index(client, &self.namespaces).await;
        };
        let index = store
            .flux_ownership_index(source_key.clone(), self.cluster_context.clone(), || {
                fetch_flux_ownership_index(client)
            })
            .await?;
        Ok(filter_flux_ownership_index(
            Arc::unwrap_or_clone(index),
            &self.namespaces,
        ))
    }
}

#[cfg(test)]
#[path = "topology_reader_tests.rs"]
mod tests;
