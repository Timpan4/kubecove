use kubecove_lib::{
    commands::{
        AccountStore, AppUsageMonitor, ArgoConnectionStore, BackendCancellationRegistry,
        ClusterLiveStore, ContainerTransferRegistry, ContainerTransferReviewStore,
        DebugContainerReviewStore, ExternalProviderStore, FluxOperationReviewStore, HelmChartStore,
        HelmOperationReviewStore, HelmRunRegistry, PlanReviewStore, PlanRunRegistry,
        PodExecRegistry, PortForwardRegistry, ResourceActionReviewStore, SessionScope,
        StreamRegistry, cancel_workspace_requests,
    },
    models::AppError,
    runtime::State,
};
use std::{future::Future, sync::Arc};

pub struct BackendState {
    pub live_store: ClusterLiveStore,
    pub cancellation: BackendCancellationRegistry,
    pub streams: StreamRegistry,
    pub port_forwards: PortForwardRegistry,
    pub pod_exec: PodExecRegistry,
    pub usage: AppUsageMonitor,
    pub argo: ArgoConnectionStore,
    pub resource_action_reviews: ResourceActionReviewStore,
    pub account: AccountStore,
    pub flux_operation_reviews: FluxOperationReviewStore,
    pub debug_container_reviews: DebugContainerReviewStore,
    pub plan_reviews: PlanReviewStore,
    pub plan_runs: PlanRunRegistry,
    pub external_providers: ExternalProviderStore,
    pub container_transfer_reviews: ContainerTransferReviewStore,
    pub container_transfers: ContainerTransferRegistry,
    pub helm_operation_reviews: HelmOperationReviewStore,
    pub helm_runs: HelmRunRegistry,
    pub helm_charts: HelmChartStore,
    pub scope: Arc<SessionScope>,
}

impl Default for BackendState {
    fn default() -> Self {
        Self::new(SessionScope::new(None), AccountStore::default())
    }
}

impl BackendState {
    pub fn new(scope: Arc<SessionScope>, account: AccountStore) -> Self {
        // The Argo CD review store takes its secure store when built, so it
        // is built in the scope that namespaces that store.
        let argo = Arc::clone(&scope).run_sync(ArgoConnectionStore::default);
        Self {
            live_store: ClusterLiveStore::default(),
            cancellation: BackendCancellationRegistry::default(),
            streams: StreamRegistry::default(),
            port_forwards: PortForwardRegistry::default(),
            pod_exec: PodExecRegistry::default(),
            usage: AppUsageMonitor::default(),
            argo,
            resource_action_reviews: ResourceActionReviewStore::default(),
            account,
            flux_operation_reviews: FluxOperationReviewStore::default(),
            debug_container_reviews: DebugContainerReviewStore::default(),
            plan_reviews: PlanReviewStore::default(),
            plan_runs: PlanRunRegistry::default(),
            external_providers: ExternalProviderStore::default(),
            container_transfer_reviews: ContainerTransferReviewStore::default(),
            container_transfers: ContainerTransferRegistry::default(),
            helm_operation_reviews: HelmOperationReviewStore::default(),
            helm_runs: HelmRunRegistry::default(),
            helm_charts: HelmChartStore::default(),
            scope,
        }
    }

    /// Runs `future` in this session's scope. Everything that reaches the
    /// backend library on behalf of a session goes through here.
    pub async fn scoped<F: Future>(&self, future: F) -> F::Output {
        Arc::clone(&self.scope).run(future).await
    }

    pub(crate) fn stop_streams(&self) {
        self.streams.stop_all();
        self.pod_exec.stop_all();
        self.port_forwards.stop_all();
        self.container_transfers.stop_all();
    }

    pub async fn cleanup(&self) -> Result<(), AppError> {
        self.stop_streams();
        self.scoped(cancel_workspace_requests(
            State::new(&self.cancellation),
            State::new(&self.live_store),
            State::new(&self.argo),
        ))
        .await?;
        Ok(())
    }
}

// Command dispatch reaches session state by the type a command declares.
macro_rules! managed_state {
    ($($field:ident: $state:ty),+ $(,)?) => {
        $(impl AsRef<$state> for BackendState {
            fn as_ref(&self) -> &$state {
                &self.$field
            }
        })+
    };
}

managed_state! {
    live_store: ClusterLiveStore,
    cancellation: BackendCancellationRegistry,
    streams: StreamRegistry,
    port_forwards: PortForwardRegistry,
    pod_exec: PodExecRegistry,
    usage: AppUsageMonitor,
    argo: ArgoConnectionStore,
    resource_action_reviews: ResourceActionReviewStore,
    account: AccountStore,
    flux_operation_reviews: FluxOperationReviewStore,
    debug_container_reviews: DebugContainerReviewStore,
    plan_reviews: PlanReviewStore,
    plan_runs: PlanRunRegistry,
    external_providers: ExternalProviderStore,
    container_transfer_reviews: ContainerTransferReviewStore,
    container_transfers: ContainerTransferRegistry,
    helm_operation_reviews: HelmOperationReviewStore,
    helm_runs: HelmRunRegistry,
    helm_charts: HelmChartStore,
}
