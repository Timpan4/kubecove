//! Classifies read failures the way `src/lib/friendly-errors.ts` does, so the
//! native error panel shows the same title, summary and next step as the web.
//! Pure logic only: `feedback.rs` renders the result.

use kubecove_lib::models::{
    AppErrorKind, CredentialFailure, RbacAccessReviewTarget, ResourceSummary,
    redact_sensitive_detail,
};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bucket {
    KubeconfigConfig,
    Authentication,
    ForbiddenRbac,
    NotFoundStale,
    Validation,
    Serialization,
    AdmissionPolicy,
    ImmutableField,
    FieldManagerConflict,
    LiveSessionTargetUnavailable,
    ProviderDiscoveryUnavailable,
    NetworkTransient,
    UnsupportedOperation,
    Unknown,
}

/// The `FriendlyErrorOperation` values the native reads report. Each maps to
/// the subject the web's summary sentences use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Contexts,
    Details,
    ResourceDetailsRead,
    Resources,
    /// `surfaceLoad`: a page's whole read, as `SurfaceFrame.svelte` reports it.
    Surface,
    /// `providerDetection`: the Argo CD and Flux detection reads.
    ProviderDetection,
    YamlDryRun,
    Exec,
}

impl Operation {
    fn subject(self) -> &'static str {
        match self {
            Self::Exec => "exec session",
            Self::Contexts => "cluster contexts",
            Self::Details | Self::ResourceDetailsRead => "resource details",
            Self::Resources => "resources",
            Self::Surface => "this view",
            Self::ProviderDetection => "provider data",
            Self::YamlDryRun => "dry run",
        }
    }
}

/// `FriendlyErrorContext` without the permission handoff, which the caller
/// supplies separately. `compact` is the presentation mode, which the view reads.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Context<'a> {
    pub operation: Option<Operation>,
    pub fallback_title: Option<&'a str>,
    pub target: Option<&'a str>,
    pub partial: bool,
    pub compact: bool,
    /// The failed local credential plugin (ADR 0038), which replaces the
    /// classified copy as `credential-failure.ts` does.
    pub credential: Option<&'a CredentialFailure>,
}

#[derive(Debug)]
pub(crate) struct Presentation {
    pub bucket: Bucket,
    pub title: String,
    pub summary: String,
    pub still_works: Option<&'static str>,
    pub next: Option<&'static str>,
    /// Partial failures use the warning tone; the others are destructive.
    pub warning: bool,
}

/// `MESSAGE_BUCKETS`, in the web's priority order. The first match wins.
static MESSAGE_BUCKETS: LazyLock<Vec<(Bucket, Regex)>> = LazyLock::new(|| {
    const PATTERNS: [(Bucket, &str); 12] = [
        (
            Bucket::ImmutableField,
            r"(?i)pod updates may not change fields|field is immutable|fieldvalueforbidden|immutable",
        ),
        (
            Bucket::FieldManagerConflict,
            r"(?i)fieldmanagerconflict|field manager conflict|conflicts? with|apply failed with conflicts",
        ),
        (
            Bucket::AdmissionPolicy,
            r"(?i)admission webhook|denied the request|podsecurity|policy.*denied|violates",
        ),
        (
            Bucket::Authentication,
            r"(?i)\bunauthorized\b|\b401\b|authentication (?:failed|required)|invalid credentials?|expired (?:token|credential)|token has expired|exec (?:credential )?plugin.*(?:failed|error)",
        ),
        (
            Bucket::ForbiddenRbac,
            r"(?i)\bforbidden\b|\b403\b|cannot (?:get|list|watch|create|patch|update|delete)\b",
        ),
        (
            Bucket::NotFoundStale,
            r"(?i)\bnot ?found\b|\b404\b|no such resource",
        ),
        (
            Bucket::KubeconfigConfig,
            r"(?i)kubeconfig|current context|failed to infer config|no configuration has been provided|invalid configuration|context .* not found",
        ),
        (
            Bucket::LiveSessionTargetUnavailable,
            r"(?i)no ready pod|no matching pods?|selector.*matched no pods?|container .* not found|address already in use|port .*already in use|port-forward|exec session",
        ),
        (
            Bucket::ProviderDiscoveryUnavailable,
            r"(?i)discovery|customresourcedefinition|\bcrd\b|metrics\.k8s\.io|metrics api|provider.*unavailable|provider.*detect",
        ),
        (
            Bucket::NetworkTransient,
            r"(?i)serviceerror|client error \(connect\)|failed to connect|timed? out|connection refused|connection reset|unreachable|temporarily unavailable|transport|tls|certificate|dns|i/o timeout",
        ),
        (
            Bucket::Serialization,
            r"(?i)serialize|serialization|deserialize|json|yaml.*format|parse",
        ),
        (
            Bucket::Validation,
            r"(?i)validation|invalid|required|must be|missing",
        ),
    ];
    // Literal patterns from friendly-errors.ts; a failure here is a code bug.
    PATTERNS
        .into_iter()
        .map(|(bucket, pattern)| (bucket, Regex::new(pattern).expect("static pattern")))
        .collect()
});

/// `KIND_BUCKETS`, keyed by the camelCase `AppErrorKind` names.
fn kind_bucket(kind: AppErrorKind) -> Option<Bucket> {
    Some(match kind.as_str() {
        "admissionDenied" => Bucket::AdmissionPolicy,
        "authentication" | "credentialUnavailable" | "unauthorized" => Bucket::Authentication,
        "fieldManagerConflict" => Bucket::FieldManagerConflict,
        "forbidden" => Bucket::ForbiddenRbac,
        "immutableField" => Bucket::ImmutableField,
        "invalidResource" | "validation" => Bucket::Validation,
        "kubeconfig" | "kubeconfigConfig" => Bucket::KubeconfigConfig,
        "liveSessionTargetUnavailable" => Bucket::LiveSessionTargetUnavailable,
        "network" | "networkTransient" => Bucket::NetworkTransient,
        "notFound" => Bucket::NotFoundStale,
        "providerDiscoveryUnavailable" | "providerUnavailable" => {
            Bucket::ProviderDiscoveryUnavailable
        }
        "serialization" => Bucket::Serialization,
        "unsupportedOperation" => Bucket::UnsupportedOperation,
        _ => return None,
    })
}

/// `friendlyErrorBucket`: the error kind wins when it maps, otherwise the
/// message text decides.
pub(crate) fn bucket(kind: Option<AppErrorKind>, message: &str) -> Bucket {
    if let Some(bucket) = kind.and_then(kind_bucket) {
        return bucket;
    }
    MESSAGE_BUCKETS
        .iter()
        .find(|(_, pattern)| pattern.is_match(message))
        .map_or(Bucket::Unknown, |(bucket, _)| *bucket)
}

/// `requiredPermissionForResource` in `src/features/rbac/handoff.ts`.
pub(crate) fn resource_permission(
    resource: &ResourceSummary,
    verb: &str,
) -> Option<RbacAccessReviewTarget> {
    let provided = resource
        .plural
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_group = resource.group.as_deref().map(str::trim);
    let (api_group, version) = if let Some(api) = resource.api_version.as_deref() {
        let (group, version) = match api.split_once('/') {
            Some(("", _)) => return None,
            Some(parts) => parts,
            None => ("", api),
        };
        if version.is_empty()
            || version.contains('/')
            || api.contains(char::is_whitespace)
            || explicit_group.is_some_and(|value| value != group)
        {
            return None;
        }
        (group, version)
    } else {
        (explicit_group.unwrap_or_default(), "")
    };
    let descriptor = if provided.is_none() || resource.namespaced.is_none() {
        kubecove_lib::commands::builtin_kinds::builtin_kind(&resource.kind)
            .filter(|kind| kind.table && kind.group == api_group && kind.version == version)
    } else {
        None
    };
    let plural = provided.or_else(|| descriptor.map(|kind| kind.plural))?;
    if verb.trim().is_empty() {
        return None;
    }
    let namespace = resource
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let namespaced = resource
        .namespaced
        .or_else(|| descriptor.map(|kind| kind.namespaced));
    if namespaced == Some(true) && namespace.is_none() {
        return None;
    }
    Some(RbacAccessReviewTarget::Resource {
        verb: verb.trim().to_owned(),
        resource: plural.to_owned(),
        api_group: api_group.to_owned(),
        namespace: (namespaced != Some(false)).then_some(namespace).flatten(),
        subresource: None,
        name: Some(resource.name.clone()),
    })
}

fn subject(context: &Context<'_>) -> &'static str {
    context.operation.map_or("this request", Operation::subject)
}

fn target_suffix(context: &Context<'_>) -> String {
    context
        .target
        .map_or_default(|target| format!(" for {target}"))
}

/// `partialTitle`: partial failures may replace the fixed title.
fn partial_title(context: &Context<'_>, fallback: &str) -> String {
    if !context.partial {
        return fallback.to_owned();
    }
    context
        .fallback_title
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Some {} could not load", subject(context)))
}

/// `credentialNextStep` in `src/lib/credential-failure.ts`. Without a copyable
/// command, a partial one would read a different kubeconfig.
const fn credential_next_step(failure: &CredentialFailure) -> &'static str {
    if failure.reproduce.is_some() {
        "Run the sign-in command in a terminal to see its full output, fix the sign-in, then retry."
    } else {
        "Check this context's user entry in the kubeconfig files below, fix the sign-in, then retry."
    }
}

/// `credentialSummary` in `src/lib/credential-failure.ts`.
fn credential_summary(failure: &CredentialFailure) -> String {
    match failure.exit_status {
        Some(status) => format!(
            "The sign-in command {} exited with status {status}.",
            failure.command
        ),
        None => format!("The sign-in command {} failed.", failure.command),
    }
}

/// `credentialDetails` in `src/lib/credential-failure.ts`.
pub(crate) fn credential_details(failure: &CredentialFailure) -> Vec<(&'static str, String)> {
    let mut rows = vec![("Context", failure.context.clone())];
    if let Some(user) = &failure.user {
        rows.push(("User", user.clone()));
    }
    rows.push(("Command", failure.command.clone()));
    rows.extend(
        failure
            .kubeconfig
            .iter()
            .map(|path| ("Kubeconfig", path.clone())),
    );
    rows
}

/// `friendlyError`: builds the title, summary and next step for a failure.
pub(crate) fn present(
    kind: Option<AppErrorKind>,
    message: &str,
    context: &Context<'_>,
) -> Presentation {
    let bucket = bucket(kind, message);
    if let Some(failure) = context.credential {
        return Presentation {
            bucket: Bucket::Authentication,
            title: format!("Could not sign in to {}", failure.context),
            summary: credential_summary(failure),
            still_works: None,
            next: Some(credential_next_step(failure)),
            warning: context.partial,
        };
    }
    let subject = subject(context);
    let target = target_suffix(context);
    let warning = context.partial;
    let plain = |title: String, summary: String| Presentation {
        bucket,
        title,
        summary,
        still_works: None,
        next: None,
        warning,
    };
    let with_next = |title: String, summary: String, next: &'static str| Presentation {
        next: Some(next),
        ..plain(title, summary)
    };
    match bucket {
        Bucket::UnsupportedOperation => Presentation {
            title: context
                .fallback_title
                .unwrap_or("This operation is unavailable")
                .to_owned(),
            summary: redact_sensitive_detail(message),
            ..plain(String::new(), String::new())
        },
        Bucket::Authentication => with_next(
            partial_title(context, "Kubernetes authentication failed"),
            format!("KubeCove could not authenticate while loading {subject}{target}."),
            "Sign in through the selected context's credential provider or refresh its credentials, then retry.",
        ),
        Bucket::KubeconfigConfig => with_next(
            partial_title(context, "KubeCove could not load the selected kubeconfig"),
            "The selected kubeconfig source is missing, invalid, or has no usable context."
                .to_owned(),
            "Choose another kubeconfig source or fix the selected kubeconfig, then retry.",
        ),
        Bucket::ForbiddenRbac
            if matches!(context.operation, Some(Operation::ResourceDetailsRead)) =>
        {
            with_next(
                partial_title(
                    context,
                    "Kubernetes denied the last request for resource details",
                ),
                format!(
                    "The selected context could connect, but Kubernetes RBAC denied the request{target}."
                ),
                "If access has changed, reload the resource details. Otherwise, ask a cluster admin for access.",
            )
        }
        Bucket::ForbiddenRbac => with_next(
            partial_title(context, "KubeCove does not have permission for this"),
            format!(
                "The current context can connect, but Kubernetes RBAC denied {subject}{target}."
            ),
            "Use a context with the required permission or ask a cluster admin to grant access.",
        ),
        Bucket::NotFoundStale => with_next(
            partial_title(context, "This Kubernetes object is no longer available"),
            format!(
                "Kubernetes could not find {subject}{target}. It may have been deleted or replaced."
            ),
            "Refresh the view and select the current object if it still exists.",
        ),
        Bucket::Validation => with_next(
            partial_title(context, "Kubernetes could not accept this request"),
            format!(
                "The request for {subject}{target} is missing required data or has invalid values."
            ),
            "Check the target, namespace, and YAML fields, then retry.",
        ),
        Bucket::Serialization => with_next(
            partial_title(context, "KubeCove could not format this data"),
            format!(
                "KubeCove received data for {subject}{target}, but could not convert it for this view."
            ),
            "Retry after refreshing. If it repeats, copy the technical detail for debugging.",
        ),
        Bucket::AdmissionPolicy => with_next(
            partial_title(context, "Cluster policy rejected this change"),
            format!("Kubernetes reached an admission policy while handling {subject}{target}."),
            "Adjust the YAML to satisfy the policy, or use the cluster-approved workflow.",
        ),
        Bucket::ImmutableField => with_next(
            partial_title(context, "This field cannot be changed in place"),
            format!(
                "Kubernetes blocked {subject}{target} because one or more existing fields are immutable."
            ),
            "Create a replacement resource or recreate it outside KubeCove.",
        ),
        Bucket::FieldManagerConflict => with_next(
            partial_title(context, "Another manager owns part of this resource"),
            format!(
                "Kubernetes blocked {subject}{target} because another field manager owns one or more fields."
            ),
            "Retry with force conflicts only if you mean to take ownership of those fields.",
        ),
        Bucket::LiveSessionTargetUnavailable => with_next(
            partial_title(context, "The live-session target is unavailable"),
            format!(
                "KubeCove could not start or update {subject}{target} against the selected target."
            ),
            "Check that the Pod or Service target exists, has a ready Pod, and the local port is free.",
        ),
        Bucket::ProviderDiscoveryUnavailable => Presentation {
            still_works: Some(if context.partial {
                "Other loaded data is still usable."
            } else {
                "The rest of the app is still usable."
            }),
            next: Some("Refresh after the provider CRDs or metrics API are available."),
            ..plain(
                partial_title(context, "Some provider data is unavailable"),
                format!("KubeCove could not discover or read part of {subject}{target}."),
            )
        },
        Bucket::NetworkTransient => with_next(
            partial_title(context, "KubeCove could not reach the Kubernetes API"),
            format!("The connection failed while loading {subject}{target}."),
            "Check the selected context's API endpoint, network or VPN path, and TLS certificate trust, then retry.",
        ),
        Bucket::Unknown => Presentation {
            next: Some("Copy the detail if this needs debugging."),
            ..plain(
                context
                    .fallback_title
                    .unwrap_or("KubeCove could not simplify this error yet")
                    .to_owned(),
                "The original technical error is still available below.".to_owned(),
            )
        },
    }
}
