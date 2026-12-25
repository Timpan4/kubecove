//! The fixed queries. Clients choose a template and an object, never a query.

use crate::models::{MetricTemplate, MetricUnit};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Labels that providers with several clusters commonly use. They stay in the answer, so that
/// samples of two clusters are never merged.
pub(super) const CLUSTER_LABELS: &[&str] =
    &["cluster", "cluster_id", "cluster_name", "k8s_cluster_name"];

/// A rate needs two samples, and scrapes are at most a minute apart in common setups.
const MIN_RATE_WINDOW: u32 = 240;

/// How the provider names the Pod a sample is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LabelStyle {
    Plain,
    /// Prometheus renamed the labels, because the scrape target has its own `namespace` and `pod`.
    /// The plain labels then name the exporter.
    Exported,
}

impl LabelStyle {
    pub fn namespace(self) -> &'static str {
        match self {
            Self::Plain => "namespace",
            Self::Exported => "exported_namespace",
        }
    }

    pub fn pod(self) -> &'static str {
        match self {
            Self::Plain => "pod",
            Self::Exported => "exported_pod",
        }
    }

    pub fn container(self) -> &'static str {
        match self {
            Self::Plain => "container",
            Self::Exported => "exported_container",
        }
    }
}

pub(super) struct Scope<'a> {
    pub namespace: &'a str,
    pub pods: &'a [String],
    pub cluster_labels: &'a BTreeMap<String, String>,
}

pub(super) fn unit(template: MetricTemplate) -> MetricUnit {
    match template {
        MetricTemplate::CpuUsage => MetricUnit::Cores,
        MetricTemplate::CpuThrottling => MetricUnit::Ratio,
        MetricTemplate::MemoryWorkingSet => MetricUnit::Bytes,
        MetricTemplate::OomKills | MetricTemplate::Restarts => MetricUnit::Count,
    }
}

/// `max` and not `sum`, because two scrapers of one container report the same use twice.
pub(super) fn query(
    template: MetricTemplate,
    scope: &Scope<'_>,
    style: LabelStyle,
    step_seconds: u32,
) -> String {
    let window = step_seconds.max(MIN_RATE_WINDOW);
    let select = selector(scope, style);
    let expression = match template {
        MetricTemplate::CpuUsage => {
            format!(
                r#"rate(container_cpu_usage_seconds_total{{{select},cpu=~"|total"}}[{window}s])"#
            )
        }
        MetricTemplate::CpuThrottling => format!(
            "rate(container_cpu_cfs_throttled_periods_total{{{select}}}[{window}s]) / \
             rate(container_cpu_cfs_periods_total{{{select}}}[{window}s])"
        ),
        MetricTemplate::MemoryWorkingSet => {
            format!("container_memory_working_set_bytes{{{select}}}")
        }
        MetricTemplate::OomKills => format!(
            r#"kube_pod_container_status_last_terminated_reason{{{select},reason="OOMKilled"}}"#
        ),
        MetricTemplate::Restarts => {
            format!("kube_pod_container_status_restarts_total{{{select}}}")
        }
    };
    format!("max by ({}) ({expression})", kept_labels(scope, style))
}

fn kept_labels(scope: &Scope<'_>, style: LabelStyle) -> String {
    let labels: BTreeSet<&str> = [style.namespace(), style.pod(), style.container()]
        .into_iter()
        .chain(CLUSTER_LABELS.iter().copied())
        .chain(scope.cluster_labels.keys().map(String::as_str))
        .collect();
    labels.into_iter().collect::<Vec<_>>().join(",")
}

fn selector(scope: &Scope<'_>, style: LabelStyle) -> String {
    let pods: Vec<_> = scope.pods.iter().map(|pod| regex_literal(pod)).collect();
    let mut out = format!(
        "{}={},{}=~{}",
        style.namespace(),
        quoted(scope.namespace),
        style.pod(),
        quoted(&pods.join("|")),
    );
    // cAdvisor also reports the Pod itself and its sandbox.
    let container = style.container();
    let _ = write!(out, r#",{container}!="",{container}!="POD""#);
    if style == LabelStyle::Plain {
        // Otherwise a request for the exporter's own Pod returns every Pod it reports.
        out.push_str(r#",exported_pod="""#);
    }
    for (name, value) in scope.cluster_labels {
        let _ = write!(out, ",{name}={}", quoted(value));
    }
    out
}

/// A `PromQL` string literal.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Matches only `value` itself. Prometheus anchors every regular expression.
fn regex_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if r"\.+*?()|[]{}^$".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure mode: a value that ends its string and adds a matcher or another metric.
    #[test]
    fn values_cannot_leave_their_matcher() {
        let pods = [r#"a"} or up{x=""#.to_owned(), "web.0".to_owned()];
        let labels = BTreeMap::from([("cluster".to_owned(), "dev\"\\\n".to_owned())]);
        let scope = Scope {
            namespace: r#"shop",pod=~".*"#,
            pods: &pods,
            cluster_labels: &labels,
        };
        let query = query(
            MetricTemplate::MemoryWorkingSet,
            &scope,
            LabelStyle::Plain,
            60,
        );
        assert!(
            query.contains(r#"{namespace="shop\",pod=~\".*","#),
            "{query}"
        );
        assert!(
            query.contains(r#"pod=~"a\"\\} or up\\{x=\"|web\\.0","#),
            "{query}"
        );
        assert!(query.contains(r#",cluster="dev\"\\\n"})"#), "{query}");
    }

    #[test]
    fn every_template_is_scoped_to_the_namespace_pods_and_cluster() {
        let pods = ["api-0".to_owned()];
        let labels = BTreeMap::from([("cluster".to_owned(), "dev".to_owned())]);
        let scope = Scope {
            namespace: "shop",
            pods: &pods,
            cluster_labels: &labels,
        };
        for template in [
            MetricTemplate::CpuUsage,
            MetricTemplate::CpuThrottling,
            MetricTemplate::MemoryWorkingSet,
            MetricTemplate::OomKills,
            MetricTemplate::Restarts,
        ] {
            for style in [LabelStyle::Plain, LabelStyle::Exported] {
                let query = query(template, &scope, style, 60);
                let metrics = query.matches('{').count();
                for matcher in [
                    format!(r#"{}="shop""#, style.namespace()),
                    format!(r#"{}=~"api-0""#, style.pod()),
                    r#",cluster="dev""#.to_owned(),
                ] {
                    assert_eq!(query.matches(&matcher).count(), metrics, "{query}");
                }
            }
        }
    }
}
