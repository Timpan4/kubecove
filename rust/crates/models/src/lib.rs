mod access_capacity;
mod account;
mod argo;
mod cancellation;
mod cluster;
mod command_contract;
#[cfg(test)]
mod command_ownership;
mod container_files;
mod credential;
mod debug_containers;
mod delivery;
mod delivery_list;
mod diagnostics;
mod discovery;
mod error;
mod events;
mod external_metrics;
mod fleet;
mod flux;
mod flux_automation;
mod flux_operations;
mod gateway;
mod gitops_admin;
mod gitops_controllers;
mod gitops_definitions;
mod health;
mod helm;
mod helm_operations;
mod incidents;
mod manifest_projects;
mod mcp;
mod metrics;
mod my_workspaces;
mod namespace;
mod operations;
mod plans;
mod printer_columns;
mod profile;
mod rbac;
mod recovery;
mod redaction;
mod request_path;
mod resource;
mod resource_actions;
mod resource_compare;
mod rollout_diagnosis;
mod sessions;
mod source_consumers;
mod storage_diagnosis;
mod streams;
mod topology_groups;
mod tunnel;
mod usage;
mod workload_diagnosis;

pub use account::{
    AccessRefusal, AccessRefusalReason, AccessRoute, AccountSession, IgnoredGroup,
    IgnoredGroupReason, KubecoveUser, KubecoveUserChange, KubecoveUserState, KubecoveUserUpdate,
    KubecoveUsers, MyAccount, ReadOnlyCap, SignedInUser,
};
pub use argo::normalize_service_tunnel_endpoint;
pub use argo::{
    ArgoActiveOperation, ArgoAppProjectDetails, ArgoAppProjectSummary, ArgoApplicationDetails,
    ArgoApplicationHistory, ArgoApplicationInspector, ArgoApplicationRef,
    ArgoApplicationSetDetails, ArgoApplicationSetSummary, ArgoApplicationSourceSummary,
    ArgoApplicationSummary, ArgoConfirmedTarget, ArgoConnectedFallback, ArgoConnectionProfile,
    ArgoConnectionStatus, ArgoInspectionFailure, ArgoManagedResource, ArgoOperationConfirmation,
    ArgoOperationPreflight, ArgoOperationRequest, ArgoOperationResult, ArgoRecordedSync,
    ArgoRecordedSyncResource, ArgoResourceComparison, ArgoServerCapability, ArgoServerEndpoint,
    ArgoServiceTunnelUnavailableReason, ArgoTunnelTargetPreview,
};
pub use cancellation::{CancelBackendRequestsResult, CancelWorkspaceRequestsResult};
pub use cluster::ClusterContext;
pub use command_contract::{CommandArgs, CommandTransport, DECLARED_COMMANDS, DeclaredCommand};
pub use credential::{CredentialFailure, CredentialIdentity, CredentialPluginError};
pub use delivery::{
    DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryContainer, DeliveryController, DeliveryDestination, DeliveryDestinationState,
    DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryGenerator, DeliveryIdentity,
    DeliveryLineage, DeliveryObjectRef, DeliveryOverwrite, DeliveryOverwriteEffect, DeliveryParent,
    DeliveryParentRelation, DeliveryPod, DeliveryPodRevision, DeliveryProvider, DeliveryRevision,
    DeliveryRevisionRole, DeliveryRollout, DeliverySource, DeliverySourceRole, DeliveryState,
    DeliveryStatusFact, DeliveryTargetRole, DeliveryTrace, DeliveryTraceTarget, DeliveryValuesFile,
    DeliveryWorkload,
};
pub use delivery_list::{DeliveryListFacts, DeliveryListOwner, DeliveryProblem};
pub use diagnostics::{
    BackendCacheDiagnosticSnapshot, BackendDiagnosticEvent, BackendDiagnosticField,
    BackendDiagnosticStatus,
};
pub use discovery::DiscoveredResourceKind;
pub use error::{AppError, AppErrorKind};
pub use error::{
    RequestRefused, WorkspaceRequestCancelled, is_auth_error, kube_error_kind, never_sent,
};
pub use events::{ResourceEventSummary, WorkspaceEvent, WorkspaceEvents};
pub use flux::{
    FluxDetectionSummary, FluxInventoryResource, FluxResourceDetails, FluxResourceKind,
    FluxResourceSummary,
};
pub use flux_automation::{
    FluxAutomationSupport, FluxAutomationTarget, FluxAutomationTrace, FluxImagePath, FluxImageStep,
    FluxImageStepKind, FluxImageStepState, FluxTraceObject, FluxTraceRole,
};
pub use flux_operations::{
    FluxFieldChange, FluxOperationAvailability, FluxOperationConfirmation, FluxOperationConsumers,
    FluxOperationKind, FluxOperationObservation, FluxOperationPermission, FluxOperationPreview,
    FluxOperationRequest, FluxOperationResult, FluxOperationState, FluxOperationStateRequest,
    FluxOperationTarget, FluxQueuedChange, FluxQueuedState, FluxReleaseSettings, FluxRemediation,
    FluxSubmission,
};
pub use gateway::{
    GatewayAttachedRoute, GatewayBackend, GatewayClassDetail, GatewayCondition, GatewayDetail,
    GatewayEndpointState, GatewayFreshness, GatewayGrantState, GatewayInspection, GatewayListener,
    GatewayObject, GatewayObjectState, GatewayPortState, GatewayRouteDetail, GatewayRouteParent,
    GatewayRouteRule, GatewayTarget, GatewayTone, GatewayVerdict,
};
pub use gitops_controllers::{
    GitOpsAbsentController, GitOpsController, GitOpsControllerHealth, GitOpsControllerInstance,
    GitOpsControllerState, GitOpsFailingContainer, GitOpsProvider, GitOpsProviderHealth,
    GitOpsProviderState, GitOpsReadGap, GitOpsReadOutcome, GitOpsServedApi, GitOpsTransitionSource,
    GitOpsVersionSource,
};
pub use health::{
    HealthAssessment, HealthAssessmentCompleteness, HealthAssessmentEvidence,
    HealthAssessmentFields, HealthAssessmentInput, HealthAssessmentSource, HealthAssessmentState,
    argo_application_set_health_assessment, argo_health_assessment, condition_evidence,
    evaluate_health,
};
pub use helm::{
    HelmManifestResourceSummary, HelmManifestSummary, HelmReconciliationResource,
    HelmReconciliationStatus, HelmReconciliationTotals, HelmReleaseDetails, HelmReleaseList,
    HelmReleaseReconciliation, HelmReleaseSummary, HelmValuesSummary,
};
pub use incidents::{
    IncidentCockpitItem, IncidentCockpitSummary, IncidentSeverity, IncidentSignalState,
    IncidentSignalSummary,
};
pub use mcp::McpStatus;
pub use metrics::{
    ResourceMetricSummary, ResourceMetricsAvailability, ResourceMetricsAvailabilityStatus,
    ResourceMetricsSummary,
};
pub use my_workspaces::{
    MAX_WORKSPACE_BYTES, MAX_WORKSPACES_PER_USER, MyWorkspace, MyWorkspaceSaved, MyWorkspaceUpdate,
    MyWorkspaces,
};
pub use namespace::NamespaceSummary;
pub use operations::{ClusterOperationResult, ClusterOperationTarget};
pub use printer_columns::{
    PrinterCell, PrinterCells, PrinterColumn, PrinterColumnType, PrinterColumns, PrinterUnavailable,
};
pub use profile::{
    ProfileCompatibility, ProfileCondition, ProfileFact, ProfileLink, ProfileLinkState,
    ProfileObject, ProfileRead, ProfileReadState, ProfileSummary, ProfileSupport, ProfileTarget,
    ProfileTone, ResourceProfile,
};
pub use rbac::{
    RbacAccessReviewIdentity, RbacAccessReviewOutcome, RbacAccessReviewRequest,
    RbacAccessReviewResult, RbacAccessReviewTarget, RbacBindingSummary, RbacCoverageStatus,
    RbacFamily, RbacFamilyCoverage, RbacInspectionSummary, RbacNamespaceAccessSummary,
    RbacRequestMode, RbacRiskIndicator, RbacRiskLevel, RbacRoleSummary, RbacRuleSummary,
    RbacSubjectSummary, ServiceAccountSummary,
};
pub use recovery::{
    RecoveryAction, RecoveryOperationMark, RecoveryReport, RecoveryRequest, RecoverySnapshot,
    RecoveryStage, RecoveryStageKind, RecoveryStageState, RecoveryTarget, RecoveryVerdict,
    RecoveryWorkloadMark,
};
pub use redaction::redact_sensitive_detail;
pub use request_path::{
    PathChange, PathFinding, PathFindingCode, PathFindingSeverity, PathObject, PathRelated,
    PathStep, RequestPath, RequestRoute, ServicePath,
};
pub use resource::{
    DeploymentRevision, GitOpsOwnerSummary, KubernetesYamlLintDiagnostic, KubernetesYamlLintResult,
    KubernetesYamlLintSeverity, KubernetesYamlLintStatusNote, OwnerReferenceSummary,
    ResourceContainerPort, ResourceDetailRow, ResourceDetailSection, ResourceDetailsFull,
    ResourceFields, ResourceHealth, ResourceListRequest, ResourceListVersion, ResourceScopeFailure,
    ResourceScopeResult, ResourceSummary, ResourceTopology, StatefulSetRevision,
    StatefulSetRevisions, TopologyEdge, TopologyNode, TopologyReference, TopologyRelation,
    TopologyUsage, VersionedList, YamlApplyPreview, YamlApplyRequest, YamlApplyResult,
    YamlApplyTarget, YamlEncoding, YamlViewMode,
};
pub use resource_actions::{
    ResourceActionConfirmation, ResourceActionContainer, ResourceActionController,
    ResourceActionEdits, ResourceActionEnv, ResourceActionKind, ResourceActionPermission,
    ResourceActionPreview, ResourceActionRequest, ResourceActionRevision, ResourceActionState,
    ResourceActionStateRequest, ResourceContainerEdit, ResourceEnvEdit,
};
pub use resource_compare::ResourceCompareSide;
pub use rollout_diagnosis::{
    RolloutClaim, RolloutCondition, RolloutDiagnosis, RolloutEvent, RolloutEvidence,
    RolloutEvidenceSource, RolloutFact, RolloutFactField, RolloutFailure, RolloutFailureKind,
    RolloutGap, RolloutGapStatus, RolloutImage, RolloutNextStep, RolloutNextTab, RolloutObjectRef,
    RolloutObserved, RolloutReplicas, RolloutRevision, RolloutState,
};
pub use sessions::{
    LiveSessionCleanupRequest, LiveSessionCleanupResult, PodExecConfirmation,
    PodExecSessionMessage, PodExecSessionRequest, PodExecSessionStatus, PodExecSessionSummary,
    PodExecTerminalSize, PortForwardRequest, PortForwardScheme, PortForwardSessionStatus,
    PortForwardSessionSummary,
};
pub use source_consumers::{
    SourceConsumer, SourceConsumers, SourceConsumersScope, SourceConsumersTarget,
    SourceContextCoverage, SourceCoverageState, SourceOrigin, SourceRevisionState,
};
pub use storage_diagnosis::{
    StorageBinding, StorageClaimDiagnosis, StorageConsumer, StorageDiagnosis, StorageEvent,
    StorageFinding, StorageLink, StorageObject, StorageReadState, StorageSeverity,
};
pub use streams::{
    AggregatedLogStreamRequest, CHANNEL_MESSAGE_ENVELOPE_BYTES, LogLineSource, LogPodSelection,
    LogSourceSelection, LogSourceState, LogSourceStatus, LogTimeRange, MAX_WEBSOCKET_MESSAGE_BYTES,
    PodLogStreamRequest, ResourceCacheRefreshResult, ResourceWatchStart, StreamMessage,
    StreamStatus, WatchResourceKey, WatchResourceKind, WatchResourceTarget,
};
pub use topology_groups::{NO_WORKLOAD, resolve_topology_workloads, topology_workloads};
pub use tunnel::{
    MAX_TUNNEL_FRAME_BYTES, MAX_TUNNEL_PAYLOAD_BYTES, decode_tunnel_frame, encode_tunnel_frame,
    is_tunnel_connection_id,
};
pub use usage::{AppUsageMemory, AppUsageMetrics, AppUsageMetricsBreakdown};
pub use workload_diagnosis::{
    AutoscalerMetric, AutoscalerStatus, CreationRefusal, CronJobRuns, CronRun, DeclaredConstraint,
    EffectiveRequest, FailedContainer, FailedPod, JobOutcome, JobState, NamedQuota, NodeAmount,
    NodeCapacity, NodeRoom, PodClaim, PodScheduling, QuotaLimit, ReportedCondition, ReportedEvent,
    SchedulerReason, SchedulerReasons, WorkloadDiagnosis,
};

/// Loopback redirect path for native OIDC sign-in.
pub const OIDC_CALLBACK_PATH: &str = "/kubecove/callback";

// Areas own their list of types.
pub use access_capacity::*;
pub use container_files::*;
pub use debug_containers::*;
pub use external_metrics::*;
pub use fleet::*;
pub use gitops_admin::*;
pub use gitops_definitions::*;
pub use helm_operations::*;
pub use manifest_projects::*;
pub use plans::*;
