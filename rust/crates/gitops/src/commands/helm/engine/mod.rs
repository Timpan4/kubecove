//! Helm rendering through the bundled, credential-free `helm-engine` (ADR 0050).
//!
//! The engine gets bytes and gives bytes. `KubeCove` reads the cluster for it, stores the release and
//! applies the objects itself.
mod lookup;
mod process;
mod protocol;
#[cfg(test)]
mod tests;

pub(super) use process::EngineSession;
pub(super) use protocol::{PatchInput, ReleaseOptions};

use super::sensitive::Sensitive;
use crate::models::{
    AppError, AppErrorKind, HelmChartDependency, HelmChartIdentity, HelmEngineStatus,
    HelmTemplateLookup,
};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use kube::Client;
use process::EngineFailure;
use protocol::{
    ChartFacts, Decode, EngineError, Inspect, LookupAnswer, PROTOCOL, Patch, Render, RenderedChart,
    Request,
};
use serde_json::{Map, Value};

/// A lookup can depend on the answer to another one. Real charts need one or two rounds.
const MAX_LOOKUP_ROUNDS: usize = 8;
const MAX_LOOKUPS: usize = 200;
/// A template can cut or encode a value before it puts it in an error, so nothing finds it there.
const WITHHELD: &str = "The chart read a Secret before this, so KubeCove does not show the reason.";

pub(super) async fn status() -> HelmEngineStatus {
    match process::version().await {
        Ok(version) => HelmEngineStatus {
            available: true,
            helm_version: Some(version.helm),
            reason: None,
        },
        Err(error) => HelmEngineStatus {
            available: false,
            helm_version: None,
            reason: Some(error.message),
        },
    }
}

/// What a chart archive says about itself.
pub(super) struct Inspection {
    pub(super) chart: HelmChartIdentity,
    pub(super) description: Option<String>,
    pub(super) kube_version: Option<String>,
    pub(super) deprecated: bool,
    pub(super) dependencies: Vec<HelmChartDependency>,
    pub(super) crds: Vec<String>,
    pub(super) uses_lookup: bool,
    pub(super) default_values_yaml: String,
    pub(super) has_schema: bool,
}

pub(super) async fn inspect(
    session: &EngineSession,
    archive: &[u8],
) -> Result<Inspection, AppError> {
    let response = process::request(
        session,
        &Request {
            protocol: PROTOCOL,
            inspect: Some(Inspect { chart: archive }),
            ..Request::default()
        },
    )
    .await
    // Inspecting reads no values of the user, so the message holds none.
    .map_err(|failure| match failure {
        EngineFailure::Unavailable(error) => error,
        EngineFailure::Refused(error) => AppError::new(
            format!("This chart cannot be used: {}", error.message),
            AppErrorKind::Validation,
        ),
    })?;
    let inspected = response.inspect.ok_or_else(incomplete)?;
    let ChartFacts {
        name,
        version,
        app_version,
        description,
        kube_version,
        deprecated,
        dependencies,
        crds,
        uses_lookup,
    } = inspected.chart;
    Ok(Inspection {
        chart: HelmChartIdentity {
            name,
            version,
            app_version,
        },
        description,
        kube_version,
        deprecated,
        dependencies: dependencies
            .into_iter()
            .map(|dependency| HelmChartDependency {
                name: dependency.name,
                version: dependency.version,
                repository: dependency.repository,
                missing: dependency.missing,
            })
            .collect(),
        crds,
        uses_lookup,
        default_values_yaml: inspected.values_yaml,
        has_schema: !inspected.schema.is_empty(),
    })
}

pub(super) struct RenderRequest<'a> {
    pub(super) archive: &'a [u8],
    pub(super) values_yaml: &'a str,
    /// The `config` of the current release, for `HelmValuesMode::Merge`.
    pub(super) base_config: Option<&'a Map<String, Value>>,
    pub(super) release: ReleaseOptions<'a>,
}

/// The parts of a new release record, and the same parts as objects. All of it is unredacted.
pub(super) struct Rendered {
    /// `chart` of the release record.
    pub(super) chart: Value,
    /// `config` of the release record.
    pub(super) config: Map<String, Value>,
    /// `manifest` of the release record.
    pub(super) manifest: String,
    /// `hooks` of the release record. `last_run` is empty.
    pub(super) hooks: Vec<Value>,
    /// `info.notes` of the release record.
    pub(super) notes: String,
    /// The objects of `manifest`, in install order.
    pub(super) objects: Vec<ManifestObject>,
    /// The object of each entry in `hooks`, in the same order.
    pub(super) hook_objects: Vec<ManifestObject>,
    pub(super) crds: Vec<ManifestObject>,
    pub(super) lookups: Vec<HelmTemplateLookup>,
    /// The found lookup objects. They can be Secrets, so use them for redaction only.
    pub(super) lookup_objects: Vec<Value>,
    /// API versions that did not answer discovery, so `.Capabilities` lacks them.
    pub(super) unavailable_apis: Vec<String>,
    /// From the Helm libraries. They can quote values.
    pub(super) warnings: Vec<String>,
}

pub(super) struct ManifestObject {
    pub(super) object: Value,
}

/// Why a chart was not rendered. Both messages can quote values and the objects in `looked_up`, so
/// they need `Sensitive::text` with those before they leave Rust.
pub(super) enum RenderFailure {
    Failed {
        error: AppError,
        looked_up: Vec<Value>,
    },
    Refused {
        reason: Refusal,
        message: String,
        looked_up: Vec<Value>,
    },
}

impl From<AppError> for RenderFailure {
    fn from(error: AppError) -> Self {
        Self::Failed {
            error,
            looked_up: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    /// `HelmSchemaState::Failed`.
    Schema,
    /// `HelmOperationPreview::missing_dependencies`.
    Dependencies,
    KubeVersion,
    Other,
}

/// Renders with the capabilities of the cluster behind `client`, and answers the `lookup` calls of
/// the templates with the user's permissions. A lookup that Kubernetes refuses fails the render.
pub(super) async fn render(
    session: &EngineSession,
    client: &Client,
    request: RenderRequest<'_>,
) -> Result<Rendered, RenderFailure> {
    let capabilities = lookup::capabilities(client).await?;
    let mut answers = Vec::new();
    match rounds(session, client, &request, &capabilities, &mut answers).await {
        Ok((rendered, decoded, warnings)) => finish(
            rendered,
            decoded,
            answers,
            capabilities.unavailable,
            warnings,
        )
        .map_err(RenderFailure::from),
        Err(failure) => Err(failed(failure, answers)),
    }
}

/// Renders until no template asks for another object. `answers` keeps every object that was read,
/// also when this fails.
async fn rounds(
    session: &EngineSession,
    client: &Client,
    request: &RenderRequest<'_>,
    capabilities: &lookup::Capabilities,
    answers: &mut Vec<LookupAnswer>,
) -> Result<(RenderedChart, Vec<Vec<ManifestObject>>, Vec<String>), EngineFailure> {
    let budget = lookup::Budget::default();
    for _ in 0..MAX_LOOKUP_ROUNDS {
        let response = process::request(
            session,
            &Request {
                protocol: PROTOCOL,
                render: Some(Render {
                    chart: request.archive,
                    values_yaml: request.values_yaml,
                    base_config: request.base_config,
                    release: request.release,
                    kube_version: &capabilities.kube_version,
                    api_versions: &capabilities.api_versions,
                    lookups: answers,
                }),
                ..Request::default()
            },
        )
        .await?;
        let mut rendered = response.render.ok_or_else(incomplete)?;
        if rendered.lookups_needed.is_empty() {
            let decoded =
                decode(session, &manifests(&rendered)?)
                    .await
                    .map_err(|error| match error.kind {
                        // It names the template from a comment that the template writes itself.
                        AppErrorKind::InvalidResource => withheld(error, answers),
                        _ => error,
                    })?;
            return Ok((rendered, decoded, response.warnings));
        }
        if answers.len() + rendered.lookups_needed.len() > MAX_LOOKUPS {
            break;
        }
        let needed = std::mem::take(&mut rendered.lookups_needed);
        let found: Vec<LookupAnswer> = stream::iter(needed)
            .map(|key| lookup::answer(client, &budget, key))
            .buffered(8)
            .try_collect()
            .await
            // It names the object, and a template can build that name from an earlier answer.
            .map_err(|error| withheld(error, answers))?;
        answers.extend(found);
    }
    Err(AppError::new(
        "The templates read too many objects from the cluster.",
        AppErrorKind::Validation,
    )
    .into())
}

fn read_a_secret(answers: &[LookupAnswer]) -> bool {
    answers
        .iter()
        .any(|answer| answer.key.kind == "Secret" && answer.object.is_some())
}

fn withheld(error: AppError, answers: &[LookupAnswer]) -> AppError {
    if read_a_secret(answers) {
        AppError::new(WITHHELD, error.kind)
    } else {
        error
    }
}

fn failed(failure: EngineFailure, answers: Vec<LookupAnswer>) -> RenderFailure {
    let after_secret = read_a_secret(&answers);
    let looked_up = answers
        .into_iter()
        .filter_map(|answer| answer.object)
        .collect();
    match failure {
        EngineFailure::Unavailable(error) => RenderFailure::Failed { error, looked_up },
        EngineFailure::Refused(EngineError { code, message }) => RenderFailure::Refused {
            reason: match code.as_str() {
                "schema" => Refusal::Schema,
                "dependencies" => Refusal::Dependencies,
                "kubeVersion" => Refusal::KubeVersion,
                _ => Refusal::Other,
            },
            message: if after_secret {
                WITHHELD.into()
            } else {
                message
            },
            looked_up,
        },
    }
}

/// The manifest, then each hook, then each CRD file.
fn manifests(rendered: &RenderedChart) -> Result<Vec<&str>, AppError> {
    let hooks = rendered
        .hooks
        .iter()
        .map(|hook| hook.get("manifest").and_then(Value::as_str))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(incomplete)?;
    Ok(std::iter::once(rendered.manifest.as_str())
        .chain(hooks)
        .chain(rendered.crds.iter().map(|crd| crd.manifest.as_str()))
        .collect())
}

/// `decoded` has the objects of [`manifests`].
fn finish(
    rendered: RenderedChart,
    decoded: Vec<Vec<ManifestObject>>,
    answers: Vec<LookupAnswer>,
    unavailable_apis: Vec<String>,
    warnings: Vec<String>,
) -> Result<Rendered, AppError> {
    let mut decoded = decoded.into_iter();
    let objects = decoded.next().unwrap_or_default();
    // Each hook entry is one document, and its index names it everywhere else.
    let hook_objects = decoded
        .by_ref()
        .take(rendered.hooks.len())
        .map(|objects| {
            let [object] = <[ManifestObject; 1]>::try_from(objects).ok()?;
            Some(object)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(incomplete)?;
    let crds = decoded.flatten().collect();
    let (lookups, lookup_objects) = shown_lookups(answers);
    Ok(Rendered {
        chart: rendered.stored_chart.ok_or_else(incomplete)?,
        config: rendered.config,
        manifest: rendered.manifest,
        hooks: rendered.hooks,
        notes: rendered.notes,
        objects,
        hook_objects,
        crds,
        lookups,
        lookup_objects,
        unavailable_apis,
        warnings,
    })
}

/// What the review says about the lookups, and the found objects. A template can use a value of a
/// Secret as the name of the next object, so the names are redacted too.
fn shown_lookups(answers: Vec<LookupAnswer>) -> (Vec<HelmTemplateLookup>, Vec<Value>) {
    let secrets = Sensitive::collect(
        [],
        answers.iter().filter_map(|answer| answer.object.as_ref()),
    );
    let shown = |text: String| Some(secrets.text(&text)).filter(|text| !text.is_empty());
    let mut lookups = Vec::with_capacity(answers.len());
    let mut objects = Vec::new();
    for LookupAnswer { key, object } in answers {
        lookups.push(HelmTemplateLookup {
            api_version: secrets.text(&key.api_version),
            kind: secrets.text(&key.kind),
            namespace: shown(key.namespace),
            name: shown(key.name),
            found: object.is_some(),
        });
        objects.extend(object);
    }
    (lookups, objects)
}

/// The objects of rendered or stored manifests, one list for each manifest. Helm reads YAML 1.1, so
/// `serde_yaml` would turn `0644` or `yes` into something else.
pub(super) async fn decode(
    session: &EngineSession,
    manifests: &[&str],
) -> Result<Vec<Vec<ManifestObject>>, AppError> {
    let response = process::request(
        session,
        &Request {
            protocol: PROTOCOL,
            decode: Some(Decode { manifests }),
            ..Request::default()
        },
    )
    .await
    .map_err(plain)?;
    let decoded = response.decode.ok_or_else(incomplete)?.manifests;
    if decoded.len() != manifests.len() {
        return Err(incomplete());
    }
    decoded
        .into_iter()
        .map(|objects| {
            objects
                .into_iter()
                .map(|decoded| match (decoded.object, decoded.error) {
                    (Some(object), None) => Ok(ManifestObject { object }),
                    // The parser's message can quote the line.
                    _ => Err(AppError::new(
                        format!(
                            "The manifest from {} is not valid YAML.",
                            decoded.source.as_deref().unwrap_or("this release")
                        ),
                        AppErrorKind::InvalidResource,
                    )),
                })
                .collect()
        })
        .collect()
}

pub(super) struct ThreeWayPatch {
    /// Strategic merge for built-in kinds, JSON merge for custom resources and CRDs.
    pub(super) strategic: bool,
    pub(super) patch: Value,
}

/// The patches that Helm's client-side apply sends, one for each object and in the same order. Use
/// them for a release whose record has no `apply_method` or has `csa`.
pub(super) async fn three_way_patches(
    session: &EngineSession,
    objects: &[PatchInput<'_>],
) -> Result<Vec<Result<ThreeWayPatch, AppError>>, AppError> {
    let response = process::request(
        session,
        &Request {
            protocol: PROTOCOL,
            patch: Some(Patch { objects }),
            ..Request::default()
        },
    )
    .await
    .map_err(plain)?;
    let patches = response.patch.ok_or_else(incomplete)?.patches;
    if patches.len() != objects.len() {
        return Err(incomplete());
    }
    Ok(patches
        .into_iter()
        .map(|output| match (output.patch, output.error) {
            (Some(patch), None) => Ok(ThreeWayPatch {
                strategic: output.strategic,
                patch,
            }),
            // The message can quote a value.
            _ => Err(AppError::new(
                "Helm cannot merge this object with the live one.",
                AppErrorKind::InvalidResource,
            )),
        })
        .collect())
}

/// For requests whose refusal is a fault of `KubeCove`. The message stays out, as it can quote values.
fn plain(failure: EngineFailure) -> AppError {
    match failure {
        EngineFailure::Unavailable(error) => error,
        EngineFailure::Refused(error) => AppError::new(
            format!("The Helm engine refused the request ({}).", error.code),
            AppErrorKind::Internal,
        ),
    }
}

fn incomplete() -> AppError {
    AppError::new(
        "The Helm engine gave an incomplete answer.",
        AppErrorKind::Internal,
    )
}
