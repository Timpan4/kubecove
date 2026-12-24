//! Provider-kind metadata shared by Flux inspection and resource ownership indexing.

use crate::models::{HealthAssessmentEvidence, HealthAssessmentSource, HealthAssessmentState};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use serde_json::{Value, json};
use std::borrow::Cow;

pub const FLUX_KINDS: &[(&str, &str, &str, &str, bool, &str)] = &[
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "GitRepository",
        "gitrepositories",
        true,
        "Sources",
    ),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "OCIRepository",
        "ocirepositories",
        true,
        "Sources",
    ),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "HelmRepository",
        "helmrepositories",
        true,
        "Sources",
    ),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "HelmChart",
        "helmcharts",
        true,
        "Sources",
    ),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "Bucket",
        "buckets",
        true,
        "Sources",
    ),
    (
        "kustomize.toolkit.fluxcd.io",
        "v1",
        "Kustomization",
        "kustomizations",
        true,
        "Kustomize",
    ),
    (
        "helm.toolkit.fluxcd.io",
        "v2",
        "HelmRelease",
        "helmreleases",
        true,
        "Helm",
    ),
    (
        "notification.toolkit.fluxcd.io",
        "v1beta3",
        "Provider",
        "providers",
        true,
        "Notifications",
    ),
    (
        "notification.toolkit.fluxcd.io",
        "v1beta3",
        "Alert",
        "alerts",
        true,
        "Notifications",
    ),
    (
        "notification.toolkit.fluxcd.io",
        "v1",
        "Receiver",
        "receivers",
        true,
        "Notifications",
    ),
    (
        "image.toolkit.fluxcd.io",
        "v1",
        "ImageRepository",
        "imagerepositories",
        true,
        "Image Automation",
    ),
    (
        "image.toolkit.fluxcd.io",
        "v1",
        "ImagePolicy",
        "imagepolicies",
        true,
        "Image Automation",
    ),
    (
        "image.toolkit.fluxcd.io",
        "v1",
        "ImageUpdateAutomation",
        "imageupdateautomations",
        true,
        "Image Automation",
    ),
];

/// Set to `disabled`, it stops source-watcher from reconciling an `ArtifactGenerator`.
pub const GENERATOR_RECONCILE: &str = "source.extensions.fluxcd.io/reconcile";

/// Whether an `ArtifactGenerator` is suspended. It has no `spec.suspend`.
pub fn generator_disabled(metadata: &ObjectMeta) -> bool {
    let annotations = metadata.annotations.as_ref();
    annotations
        .and_then(|annotations| annotations.get(GENERATOR_RECONCILE))
        .is_some_and(|value| value.eq_ignore_ascii_case("disabled"))
}

/// Why the conditions of a suspended object say nothing about its health now. `raw` is what
/// suspends it.
pub fn suspension_evidence(raw: Value) -> HealthAssessmentEvidence {
    HealthAssessmentEvidence {
        source: HealthAssessmentSource::Kubernetes,
        raw,
        state: Some(HealthAssessmentState::Unknown),
        current: true,
        reason:
            "Suspended, so Flux is not reconciling it and its conditions are the last it reported"
                .to_string(),
    }
}

/// The evidence that Flux is told not to reconcile an object of `group`.
pub(crate) fn suspension(
    group: &str,
    kind: &str,
    metadata: &ObjectMeta,
    data: &Value,
) -> Option<HealthAssessmentEvidence> {
    let raw = if group.ends_with(".toolkit.fluxcd.io") {
        // `pointer` would allocate for each part of the path, on every row.
        let suspend = data.get("spec").and_then(|spec| spec.get("suspend"));
        (suspend == Some(&Value::Bool(true))).then(|| json!({ "suspend": true }))
    } else {
        let generator = group == "source.extensions.fluxcd.io" && kind == "ArtifactGenerator";
        (generator && generator_disabled(metadata))
            .then(|| json!({ GENERATOR_RECONCILE: "disabled" }))
    };
    raw.map(suspension_evidence)
}

const HIDDEN: &str = "(hidden)";
const NOTIFICATION_GROUP: &str = "notification.toolkit.fluxcd.io";

fn notifies(group: &str, kind: &str) -> bool {
    group == NOTIFICATION_GROUP && matches!(kind, "Provider" | "Receiver" | "Alert")
}

/// Text of an object's status, without what authorizes a call to or from
/// notification-controller: a Receiver's webhook path, and every address, because a chat
/// webhook's token is in its URL path. Other kinds keep their text.
pub fn notification_text(group: &str, kind: &str, text: String) -> String {
    if !notifies(group, kind) {
        return text;
    }
    without_addresses(&without_webhook_path(&text))
}

/// Hides each word with an address in it, and the rest of an address that is quoted and has
/// whitespace in it. The whitespace and lines around it stay.
fn without_addresses(text: &str) -> String {
    let word_end = |from: usize| {
        text[from..]
            .find(char::is_whitespace)
            .map_or(text.len(), |length| from + length)
    };
    let mut result = String::with_capacity(text.len());
    let mut shown = 0;
    while let Some(found) = text[shown..].find("://") {
        let separator = shown + found;
        let start = text[shown..separator]
            .char_indices()
            .rfind(|(_, character)| character.is_whitespace())
            .map_or(shown, |(at, space)| shown + at + space.len_utf8());
        let mut end = word_end(separator);
        let quote = text[start..separator]
            .trim_end_matches(|character: char| {
                character.is_ascii_alphanumeric() || "+-.".contains(character)
            })
            .chars()
            .next_back()
            .filter(|character| "\"'`".contains(*character));
        if let Some(quote) = quote
            && !text[separator..end].contains(quote)
        {
            // Without a closing quote, nothing shows where the address ends.
            end = text[end..]
                .find(quote)
                .map_or(text.len(), |closing| word_end(end + closing));
        }
        result.push_str(&text[shown..start]);
        result.push_str("(address hidden)");
        shown = end;
    }
    result.push_str(&text[shown..]);
    result
}

fn without_webhook_path(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/hook/") {
        let (before, path) = rest.split_at(start);
        let end = path
            .find(|character: char| character.is_whitespace() || "\"'<>`,".contains(character))
            .unwrap_or(path.len());
        result.push_str(before);
        result.push_str(HIDDEN);
        rest = &path[end..];
    }
    result.push_str(rest);
    result
}

/// Applies [`notification_text`] to an object's conditions, and hides a Receiver's webhook path,
/// before any view shows its status.
pub fn hide_notification_secrets(group: &str, kind: &str, object: &mut Value) {
    if !notifies(group, kind) {
        return;
    }
    let Some(status) = object.get_mut("status") else {
        return;
    };
    // v1beta2 also had a `url` field with the same path.
    for field in ["webhookPath", "url"] {
        if let Some(value) = status.get_mut(field) {
            *value = Value::String(HIDDEN.into());
        }
    }
    for condition in status
        .get_mut("conditions")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(Value::String(message)) = condition.get_mut("message") {
            *message = notification_text(group, kind, std::mem::take(message));
        }
    }
}

/// `object` as [`hide_notification_secrets`] leaves it. Only a notification object is copied.
pub(crate) fn without_notification_secrets<'a>(
    group: &str,
    kind: &str,
    object: &'a Value,
) -> Cow<'a, Value> {
    let mut object = Cow::Borrowed(object);
    if notifies(group, kind) {
        hide_notification_secrets(group, kind, object.to_mut());
    }
    object
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_webhook_path_is_hidden_everywhere_in_its_status() {
        let mut receiver = json!({
            "spec": { "type": "github" },
            "status": {
                "webhookPath": "/hook/0a1b2c",
                "conditions": [{ "type": "Ready", "message": "Receiver initialized for path: /hook/0a1b2c" }],
            },
        });
        let mut other = receiver.clone();
        hide_notification_secrets("notification.toolkit.fluxcd.io", "Receiver", &mut receiver);
        assert!(!receiver.to_string().contains("0a1b2c"), "{receiver}");
        assert_eq!(
            receiver["status"]["conditions"][0]["message"],
            "Receiver initialized for path: (hidden)"
        );
        hide_notification_secrets("example.com", "Receiver", &mut other);
        assert_eq!(other["status"]["webhookPath"], "/hook/0a1b2c");
    }

    // Failure mode: a chat webhook's token is in the path of the address a Provider repeats.
    #[test]
    fn a_provider_condition_hides_the_address() {
        let mut provider = json!({ "status": { "conditions": [{
            "type": "Ready",
            "message": "Post \"https://hooks.example.com/services/T0/B0/fake-token\": denied",
        }] } });
        hide_notification_secrets("notification.toolkit.fluxcd.io", "Provider", &mut provider);
        assert_eq!(
            provider["status"]["conditions"][0]["message"],
            "Post (address hidden) denied"
        );
        for (message, expected) in [
            (
                "Post \"https://hooks.example.com/fake-token\":\nUnauthorized",
                "Post (address hidden)\nUnauthorized",
            ),
            (
                "first\r\nhttps://hooks.example.com/fake-token\n\tdenied\n",
                "first\r\n(address hidden)\n\tdenied\n",
            ),
            (
                "https://hooks.example.com/fake-token\tdenied",
                "(address hidden)\tdenied",
            ),
            (
                "(https://hooks.example.com/fake-token),\nhttps://b.example/fake-token; denied",
                "(address hidden)\n(address hidden) denied",
            ),
            (
                "parse \"https://hooks.example.com/a\nfake-token\": invalid\nretrying",
                "parse (address hidden) invalid\nretrying",
            ),
            (
                "parse 'https://hooks.example.com/a fake-token",
                "parse (address hidden)",
            ),
            ("no\naddress  here", "no\naddress  here"),
        ] {
            let text = notification_text(NOTIFICATION_GROUP, "Provider", message.into());
            assert_eq!(text, expected);
        }
        let kept = "stored https://git.example.com/fleet";
        assert_eq!(
            notification_text("source.toolkit.fluxcd.io", "GitRepository", kept.into()),
            kept
        );
    }
}
