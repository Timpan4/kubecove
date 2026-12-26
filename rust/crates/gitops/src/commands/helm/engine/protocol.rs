//! The JSON that `tools/helm-engine` reads and writes. Change both sides and the protocol number
//! together.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

pub(super) const PROTOCOL: u32 = 1;

#[derive(Clone, Deserialize)]
pub(super) struct Version {
    pub(super) protocol: u32,
    pub(super) helm: String,
}

/// Exactly one operation is set.
#[derive(Default, Serialize)]
pub(super) struct Request<'a> {
    pub(super) protocol: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) inspect: Option<Inspect<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) render: Option<Render<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) decode: Option<Decode<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) patch: Option<Patch<'a>>,
}

#[derive(Serialize)]
pub(super) struct Inspect<'a> {
    #[serde(serialize_with = "base64")]
    pub(super) chart: &'a [u8],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Render<'a> {
    #[serde(serialize_with = "base64")]
    pub(super) chart: &'a [u8],
    pub(super) values_yaml: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) base_config: Option<&'a Map<String, Value>>,
    pub(super) release: ReleaseOptions<'a>,
    pub(super) kube_version: &'a str,
    pub(super) api_versions: &'a [String],
    pub(super) lookups: &'a [LookupAnswer],
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::commands::helm) struct ReleaseOptions<'a> {
    pub(in crate::commands::helm) name: &'a str,
    pub(in crate::commands::helm) namespace: &'a str,
    /// The revision that this render becomes.
    pub(in crate::commands::helm) revision: i32,
    pub(in crate::commands::helm) is_upgrade: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LookupKey {
    pub(super) api_version: String,
    pub(super) kind: String,
    pub(super) namespace: String,
    pub(super) name: String,
}

#[derive(Serialize)]
pub(super) struct LookupAnswer {
    #[serde(flatten)]
    pub(super) key: LookupKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) object: Option<Value>,
}

#[derive(Serialize)]
pub(super) struct Decode<'a> {
    pub(super) manifests: &'a [&'a str],
}

#[derive(Serialize)]
pub(super) struct Patch<'a> {
    pub(super) objects: &'a [PatchInput<'a>],
}

/// The object in the stored manifest, in the new manifest and in the cluster.
#[derive(Serialize)]
pub(in crate::commands::helm) struct PatchInput<'a> {
    pub(in crate::commands::helm) original: &'a Value,
    pub(in crate::commands::helm) modified: &'a Value,
    pub(in crate::commands::helm) current: &'a Value,
}

#[derive(Default, Deserialize)]
pub(super) struct Response {
    pub(super) inspect: Option<Inspected>,
    pub(super) render: Option<RenderedChart>,
    pub(super) decode: Option<Decoded>,
    pub(super) patch: Option<Patches>,
    pub(super) error: Option<EngineError>,
    #[serde(default)]
    pub(super) warnings: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct EngineError {
    pub(super) code: String,
    pub(super) message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Inspected {
    pub(super) chart: ChartFacts,
    pub(super) values_yaml: String,
    #[serde(default)]
    pub(super) schema: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChartFacts {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) app_version: Option<String>,
    pub(super) description: Option<String>,
    pub(super) kube_version: Option<String>,
    pub(super) deprecated: bool,
    pub(super) dependencies: Vec<DependencyFact>,
    pub(super) crds: Vec<String>,
    pub(super) uses_lookup: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct DependencyFact {
    pub(super) name: String,
    pub(super) version: Option<String>,
    pub(super) repository: Option<String>,
    pub(super) missing: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RenderedChart {
    #[serde(default)]
    pub(super) lookups_needed: Vec<LookupKey>,
    pub(super) stored_chart: Option<Value>,
    #[serde(default)]
    pub(super) config: Map<String, Value>,
    pub(super) manifest: String,
    pub(super) hooks: Vec<Value>,
    pub(super) crds: Vec<CrdFile>,
    #[serde(default)]
    pub(super) notes: String,
}

#[derive(Deserialize)]
pub(super) struct CrdFile {
    pub(super) manifest: String,
}

#[derive(Deserialize)]
pub(super) struct Decoded {
    pub(super) manifests: Vec<Vec<DecodedObject>>,
}

#[derive(Deserialize)]
pub(super) struct DecodedObject {
    pub(super) source: Option<String>,
    pub(super) object: Option<Value>,
    pub(super) error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Patches {
    pub(super) patches: Vec<PatchOutput>,
}

#[derive(Deserialize)]
pub(super) struct PatchOutput {
    pub(super) strategic: bool,
    #[serde(default, deserialize_with = "present")]
    pub(super) patch: Option<Value>,
    pub(super) error: Option<String>,
}

/// Keeps a JSON null apart from an absent patch.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn base64<S: Serializer>(bytes: &&[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&STANDARD.encode(bytes))
}
