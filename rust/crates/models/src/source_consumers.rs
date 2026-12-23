//! Reverse delivery trace: everything that takes content from one source, in every context that
//! was read, with the field that links it and whether it has the source's available revision.
//!
//! It uses the evidence vocabulary of the delivery trace. A context or namespace that could not be
//! read leaves `complete` false, so an empty list alone never means that nothing uses the source.

use crate::{
    DeliveryBasis, DeliveryEvidence, DeliveryGap, DeliveryIdentity, DeliveryObjectRef,
    DeliveryProvider, DeliveryRevision,
};
use serde::{Deserialize, Serialize};

/// The source to look up: a Flux source object, or the Argo CD Application or `ApplicationSet`
/// that declares a repository, path and target revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConsumersTarget {
    pub kind: String,
    pub namespace: String,
    pub name: String,
    /// The object the user is looking at. Another live UID is reported as replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

/// Where to look. The caller passes only contexts that its workspace permits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConsumersScope {
    /// Contexts besides the source's own. A Flux reference never leaves its cluster, so these are
    /// matched by repository address.
    pub contexts: Vec<String>,
    /// Read when a context denies a list across all namespaces.
    pub namespaces: Vec<String>,
}

/// One repository, bucket or chart that the source stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceOrigin {
    /// Without credentials.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<String>,
    /// The branch, tag or version it follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured: Option<DeliveryRevision>,
    /// The revision consumers are compared with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<DeliveryRevision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceRevisionState {
    /// Every step from the source to this consumer reports the revision its input offers.
    Has,
    /// This consumer, or one it takes content from, reports another revision.
    Lacks,
    /// The reports do not settle it. The consumer's note says why.
    Unknown,
}

/// One object that takes content from the source, directly or through another consumer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConsumer {
    pub provider: DeliveryProvider,
    pub object: DeliveryObjectRef,
    /// What it takes content from: the source, or the consumer before it in the chain.
    pub via: DeliveryObjectRef,
    /// 1 for a direct consumer.
    pub depth: usize,
    /// `Inferred` when any step to it matches only a repository address. An exact object
    /// reference is `Declared`, or the basis of the field that holds it.
    pub basis: DeliveryBasis,
    /// The fields that link it to `via`, the strongest first.
    pub links: Vec<DeliveryEvidence>,
    /// The normalised address behind an inferred match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// How its path, chart or target revision differs from the source's, in the same repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differs: Option<String>,
    /// The `ApplicationSet` that owns this Application, by UID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_by: Option<DeliveryObjectRef>,
    /// The revision it last applied, or took from its input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<DeliveryRevision>,
    pub revision_state: SourceRevisionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceCoverageState {
    Complete,
    /// Some lists were denied, failed or were cut. The gaps name them.
    Incomplete,
    /// No object there can refer to this source, or the source has no address to match by.
    NotSearched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceContextCoverage {
    pub cluster: String,
    pub state: SourceCoverageState,
    pub gaps: Vec<DeliveryGap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConsumers {
    pub read_at: String,
    pub source: DeliveryObjectRef,
    pub identity: DeliveryIdentity,
    pub origins: Vec<SourceOrigin>,
    /// Each chain in order, so a consumer follows the one it takes content from.
    pub consumers: Vec<SourceConsumer>,
    /// Consumers found, of which `consumers` holds the first.
    pub total: usize,
    /// Steps that were followed from the source.
    pub depth_limit: usize,
    /// The source's own context first.
    pub coverage: Vec<SourceContextCoverage>,
    /// False when a consumer may be missing from the list.
    pub complete: bool,
    /// One sentence that states only what was read.
    pub summary: String,
    /// Gaps that belong to no single context, such as an unreadable source or a reached limit.
    pub gaps: Vec<DeliveryGap>,
}
