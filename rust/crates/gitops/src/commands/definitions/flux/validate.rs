//! What Flux refuses or does silently, from the text of one definition. The server dry run already
//! checks the schema, so only rules that need meaning are here.
use super::super::{error_at, warning};
use super::links::remote;
use super::{array, set, text};
use crate::models::{DefinitionIssue, PlanObjectRef};
use kube::api::DynamicObject;
use kubecove_kube::commands::address_secrets::hide_addresses;
use serde_json::Value;

const DURATIONS: &[&str] = &["interval", "retryInterval", "timeout"];
const NEEDS_INTERVAL: &[&str] = &[
    "GitRepository",
    "OCIRepository",
    "HelmChart",
    "Bucket",
    "Kustomization",
    "HelmRelease",
    "ImageRepository",
    "ImageUpdateAutomation",
];
struct Rules<'a> {
    object: &'a DynamicObject,
    own: &'a PlanObjectRef,
    issues: Vec<DefinitionIssue>,
}

pub(super) fn check(own: &PlanObjectRef, object: &DynamicObject) -> Vec<DefinitionIssue> {
    let mut rules = Rules {
        object,
        own,
        issues: Vec::new(),
    };
    rules.durations();
    match own.kind.as_str() {
        "GitRepository" | "OCIRepository" | "HelmRepository" => rules.source(),
        "HelmChart" => {
            rules.reference("sourceRef", &["HelmRepository", "GitRepository", "Bucket"]);
        }
        "Kustomization" => rules.kustomization(),
        "HelmRelease" => rules.release(),
        "ImagePolicy" => rules.image_policy(),
        "ImageUpdateAutomation" => rules.automation(),
        "Alert" => rules.alert(),
        "Provider" => rules.provider(),
        "Receiver" => rules.receiver(),
        _ => {}
    }
    if set(object, "/spec/suspend") {
        rules.warn(
            "suspend",
            "Flux does nothing with it until it is resumed. Suspending alone does not transfer ownership.",
        );
    }
    rules.issues
}

impl Rules<'_> {
    fn text(&self, field: &str) -> Option<&str> {
        text(&self.object.data, &format!("/spec/{field}"))
    }

    fn error(&mut self, field: &str, message: impl Into<String>) {
        let field = format!("spec.{}", field.replace('/', "."));
        self.issues.push(error_at(self.own, &field, message.into()));
    }

    fn warn(&mut self, field: &str, message: impl Into<String>) {
        let field = format!("spec.{}", field.replace('/', "."));
        self.issues.push(warning(self.own, &field, message.into()));
    }

    fn durations(&mut self) {
        for field in DURATIONS {
            let Some(value) = self.object.data.pointer(&format!("/spec/{field}")) else {
                continue;
            };
            match value.as_str().and_then(milliseconds) {
                None => self.error(field, "Write a duration such as 10m or 1h30m."),
                Some(0) => self.error(field, "The duration must be longer than zero."),
                Some(_) => {}
            }
        }
        let missing = self.object.data.pointer("/spec/interval").is_none();
        if missing && NEEDS_INTERVAL.contains(&self.own.kind.as_str()) {
            self.error("interval", "An interval is required.");
        }
    }

    fn reference(&mut self, field: &str, kinds: &[&str]) {
        let kind = self.text(&format!("{field}/kind")).map(str::to_owned);
        if self.text(&format!("{field}/name")).is_none() {
            self.error(field, "Name the object it takes its content from.");
        } else if !kind.is_some_and(|kind| kinds.contains(&kind.as_str())) {
            let field = format!("{field}/kind");
            self.error(&field, format!("Use one of {}.", kinds.join(", ")));
        }
    }

    fn source(&mut self) {
        let schemes: &[&str] = match self.own.kind.as_str() {
            "GitRepository" => &["https://", "http://", "ssh://"],
            "OCIRepository" => &["oci://"],
            _ => &["https://", "http://", "oci://"],
        };
        let url = self.text("url").unwrap_or_default().to_owned();
        if !schemes.iter().any(|scheme| url.starts_with(scheme)) {
            self.error(
                "url",
                format!("The address must start with {}.", schemes.join(", ")),
            );
        }
        if url.starts_with("http://") {
            self.warn("url", "This address is not encrypted.");
        }
        match self.own.kind.as_str() {
            "GitRepository" => {
                if self.object.data.pointer("/spec/ref").is_none() {
                    self.warn("ref", "Without a reference Flux follows the branch master.");
                }
                if url.starts_with("ssh://") && self.text("secretRef/name").is_none() {
                    self.error("secretRef", "An SSH address needs a Secret with its key.");
                }
            }
            "HelmRepository" => {
                let oci = self.text("type") == Some("oci");
                if oci != url.starts_with("oci://") {
                    self.error(
                        "type",
                        "Use type oci with an oci:// address, and only then.",
                    );
                }
                if !oci && self.object.data.pointer("/spec/interval").is_none() {
                    self.error("interval", "An interval is required.");
                }
            }
            _ => {}
        }
    }

    fn kustomization(&mut self) {
        self.reference(
            "sourceRef",
            &[
                "GitRepository",
                "OCIRepository",
                "Bucket",
                "ExternalArtifact",
            ],
        );
        match self.object.data.pointer("/spec/prune") {
            Some(Value::Bool(true)) => {}
            Some(Value::Bool(false)) => self.warn(
                "prune",
                "Objects that leave the source stay in the cluster, because pruning is off.",
            ),
            _ => self.error(
                "prune",
                "Say whether Flux prunes objects that leave the source.",
            ),
        }
        let checks = !array(&self.object.data, "/spec/healthChecks").is_empty();
        let waits = set(self.object, "/spec/wait");
        if checks && waits {
            self.warn(
                "healthChecks",
                "Flux ignores these, because spec.wait is on.",
            );
        }
        if !array(&self.object.data, "/spec/healthCheckExprs").is_empty() && !checks && !waits {
            self.warn(
                "healthCheckExprs",
                "Flux evaluates these only with spec.wait or spec.healthChecks.",
            );
        }
        for index in 0..array(&self.object.data, "/spec/healthChecks").len() {
            let field = format!("healthChecks/{index}");
            if ["kind", "name"]
                .iter()
                .any(|name| self.text(&format!("{field}/{name}")).is_none())
            {
                self.error(&field, "A health check needs a kind and a name.");
            }
        }
        if set(self.object, "/spec/force") {
            self.warn(
                "force",
                "Flux deletes and recreates objects whose immutable fields change.",
            );
        }
        self.depends_on_itself();
        self.account();
    }

    fn release(&mut self) {
        let field = |name: &str| {
            self.object
                .data
                .pointer(&format!("/spec/{name}"))
                .is_some_and(|value| !value.is_null())
        };
        match (field("chart"), field("chartRef")) {
            (true, false) => {
                // Newer versions can name an OCI chart by its address instead.
                if self.text("chart/spec/url").is_none() {
                    self.reference(
                        "chart/spec/sourceRef",
                        &["HelmRepository", "GitRepository", "Bucket"],
                    );
                    if self.text("chart/spec/chart").is_none() {
                        self.error("chart/spec/chart", "Name the chart or its path.");
                    }
                }
            }
            (false, true) => {
                self.reference(
                    "chartRef",
                    &["OCIRepository", "HelmChart", "ExternalArtifact"],
                );
            }
            _ => self.error("chart", "Use either spec.chart or spec.chartRef."),
        }
        if self.text("releaseName").is_some_and(|name| name.len() > 53) {
            self.error("releaseName", "A release name has at most 53 characters.");
        }
        self.depends_on_itself();
        self.account();
    }

    fn depends_on_itself(&mut self) {
        let own = self.own.namespace.as_deref();
        let itself = array(&self.object.data, "/spec/dependsOn")
            .iter()
            .any(|item| {
                text(item, "/name") == Some(self.own.name.as_str())
                    && text(item, "/namespace").or(own) == own
            });
        if itself {
            self.error("dependsOn", "It cannot depend on itself.");
        }
    }

    fn account(&mut self) {
        if self.text("serviceAccountName").is_none() && !remote(self.object) {
            self.warn(
                "serviceAccountName",
                "Without a service account Flux uses its own permissions, unless its controller sets a default account.",
            );
        }
    }

    fn image_policy(&mut self) {
        if self.text("imageRepositoryRef/name").is_none() {
            self.error("imageRepositoryRef", "Name the ImageRepository.");
        }
        let policies = ["semver", "alphabetical", "numerical"]
            .iter()
            .filter(|name| {
                self.object
                    .data
                    .pointer(&format!("/spec/policy/{name}"))
                    .is_some_and(|value| !value.is_null())
            })
            .count();
        if policies != 1 {
            self.error(
                "policy",
                "Use exactly one of semver, alphabetical and numerical.",
            );
        }
    }

    fn automation(&mut self) {
        self.reference("sourceRef", &["GitRepository"]);
        if self.text("git/commit/author/email").is_none() {
            self.error(
                "git/commit/author/email",
                "A commit needs an author address.",
            );
        }
    }

    fn alert(&mut self) {
        if self.text("providerRef/name").is_none() {
            self.error("providerRef", "Name the Provider that sends the messages.");
        }
        self.selected("eventSources");
    }

    fn provider(&mut self) {
        if self.text("type").is_none() {
            self.error("type", "Choose the type of the Provider.");
        }
        let mut shown = self.object.data.clone();
        hide_addresses("Provider", &mut shown, None);
        if shown.pointer("/spec/address") != self.object.data.pointer("/spec/address") {
            self.warn(
                "address",
                "This address can hold a token. Put it in the Secret that spec.secretRef names.",
            );
        }
    }

    fn receiver(&mut self) {
        let kind = self.text("type").map(str::to_owned);
        if kind.is_none() {
            self.error("type", "Choose the type of the Receiver.");
        }
        if self.text("secretRef/name").is_none() && kind.as_deref() != Some("generic-oidc") {
            self.error("secretRef", "A Receiver needs a Secret with its token.");
        }
        self.selected("resources");
    }

    fn selected(&mut self, field: &str) {
        let items = array(&self.object.data, &format!("/spec/{field}"));
        let incomplete = items
            .iter()
            .any(|item| text(item, "/kind").is_none() || text(item, "/name").is_none());
        let labels_unused = items.iter().any(|item| {
            item.get("matchLabels")
                .is_some_and(|labels| !labels.is_null())
                && text(item, "/name") != Some("*")
        });
        if items.is_empty() {
            self.error(field, "Name at least one object.");
        } else if incomplete {
            self.error(field, "Every entry needs a kind and a name.");
        }
        if labels_unused {
            self.error(field, "Use the name '*' with matchLabels.");
        }
    }
}

/// A Go duration as Flux accepts it, such as `1h30m`. `None` when it is not one.
fn milliseconds(text: &str) -> Option<u64> {
    let mut rest = text;
    let mut total = 0.0_f64;
    while !rest.is_empty() {
        let digits = rest.find(|character: char| !matches!(character, '0'..='9' | '.'))?;
        let number: f64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let (unit, factor) = [
            ("ms", 1.0),
            ("s", 1_000.0),
            ("m", 60_000.0),
            ("h", 3_600_000.0),
        ]
        .into_iter()
        .find(|(unit, _)| rest.starts_with(unit))?;
        rest = &rest[unit.len()..];
        total += number * factor;
    }
    (!text.is_empty()).then_some(total.ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::milliseconds;

    #[test]
    fn durations_follow_the_flux_pattern() {
        for (text, expected) in [
            ("10m", Some(600_000)),
            ("1h30m", Some(5_400_000)),
            ("1.5s", Some(1_500)),
            ("500ms", Some(500)),
            ("0s", Some(0)),
            ("", None),
            ("10", None),
            ("-1m", None),
            ("1d", None),
            ("1..2m", None),
        ] {
            assert_eq!(milliseconds(text), expected, "{text}");
        }
    }
}
