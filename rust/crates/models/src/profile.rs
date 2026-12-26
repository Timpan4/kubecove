//! What a bundled resource profile shows for one object: conditions, scalar facts and links to the
//! objects it names. Clients render every profile the same way and know none of the kinds.

use super::PrinterCell;
use serde::{Deserialize, Serialize};

/// The open object. `uid` is the identity the user opened, when known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileTarget {
    pub api_version: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    /// IDs of the profiles the user turned off. Nothing is read for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled: Vec<String>,
}

/// A bundled profile, as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSummary {
    pub id: String,
    pub title: String,
    /// The `group/version` of each version it covers.
    pub api_versions: Vec<String>,
    pub kind: String,
}

/// Whether a context has what a profile needs, checked without reading any object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCompatibility {
    pub id: String,
    pub cluster: String,
    pub checked_at: String,
    pub support: ProfileSupport,
    /// One sentence that says what the user will see.
    pub summary: String,
    /// The `group/version` of each version the cluster serves.
    pub served_versions: Vec<String>,
    /// Empty unless the cluster serves a version the profile covers.
    pub reads: Vec<ProfileRead>,
    /// What was not checked.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileSupport {
    Ready,
    /// Some reads are denied or could not be checked.
    Partial,
    NotServed,
    VersionMismatch,
    Unknown,
}

/// One read that a profile does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRead {
    pub label: String,
    /// Such as `list certificates.cert-manager.io`.
    pub permission: String,
    pub state: ProfileReadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileReadState {
    Allowed,
    Denied,
    NotServed,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceProfile {
    pub title: String,
    pub read_at: String,
    /// Why only the generic view shows. The lists below are empty then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    pub conditions: Vec<ProfileCondition>,
    pub facts: Vec<ProfileFact>,
    pub links: Vec<ProfileLink>,
    /// Reads that were denied, failed or cut short.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileTone {
    Good,
    Attention,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCondition {
    #[serde(rename = "type")]
    pub condition_type: String,
    /// `None` when the object does not report the condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub tone: ProfileTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The controller reported it for an earlier generation of the object.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileFact {
    pub label: String,
    /// Empty when the object does not set the field.
    pub values: Vec<PrinterCell>,
    /// Values past the limit.
    #[serde(default)]
    pub omitted: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileLinkState {
    Found,
    Missing,
    Denied,
    /// A live object has the name, but not the one the link was made for.
    Replaced,
    /// A live object has the name, but the open object does not own it.
    Unowned,
    /// The profile does not cover the kind the object names.
    Unsupported,
    Unavailable,
    /// The object names nothing here.
    NotSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLink {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<ProfileObject>,
    pub state: ProfileLinkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The condition that says whether the linked object works, on a link from a workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<ProfileCondition>,
}

/// A referenced object. `uid` comes only from a live read, so an object with one can be opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileObject {
    pub cluster: String,
    pub api_version: String,
    pub kind: String,
    /// Set for a custom kind, which is opened by its API resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plural: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}
