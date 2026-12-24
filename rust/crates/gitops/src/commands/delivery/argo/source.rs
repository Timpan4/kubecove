//! One source of an Argo CD Application spec.
use super::super::redact::without_credentials;
use super::report::{items, string};
use serde_json::Value;

/// Where a source is configured.
#[derive(Clone, Copy)]
enum Position {
    Hydrator,
    Single,
    Listed(usize),
}

/// A source, whose fields are looked up when they are asked for.
pub(in crate::commands::delivery) struct Source<'a> {
    position: Position,
    value: &'a Value,
}

/// A repository without credentials: no user part, query or fragment.
pub(in crate::commands::delivery) fn repository(url: &str) -> String {
    // An address without a scheme loses its password first, which can hold `?` or `#`.
    let url = if url.contains("://") {
        url
    } else {
        without_password(url)
    };
    let url = without_credentials(url);
    url.split(['?', '#']).next().unwrap_or_default().to_string()
}

/// An address without a scheme, without the `user:password@` before its host. `git@host:path`
/// names only a login, which stays.
pub(in crate::commands::delivery) fn without_password(address: &str) -> &str {
    match address.split_once('@') {
        Some((user, _)) if user.contains(':') => {
            address.rsplit_once('@').map_or(address, |(_, host)| host)
        }
        _ => address,
    }
}

impl<'a> Source<'a> {
    /// `ApplicationSpec.GetSources`.
    pub(in crate::commands::delivery) fn all(spec: &'a Value) -> Vec<Self> {
        let one = |position| move |value| vec![Self { position, value }];
        if let Some(hydrator) = spec.get("sourceHydrator").filter(|value| value.is_object()) {
            return one(Position::Hydrator)(hydrator);
        }
        let several = items(spec, "/sources");
        if several.is_empty() {
            return spec
                .get("source")
                .map_or_else(Vec::new, one(Position::Single));
        }
        several
            .iter()
            .enumerate()
            .map(|(index, value)| Self {
                position: Position::Listed(index),
                value,
            })
            .collect()
    }

    /// The field `source`, or the one at `hydrator` when a hydrator holds the source.
    fn text(&self, source: &str, hydrator: Option<&str>) -> &'a str {
        match self.position {
            Position::Hydrator => hydrator.map_or("", |pointer| string(self.value, pointer)),
            _ => self
                .value
                .get(source)
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_default(),
        }
    }

    pub(in crate::commands::delivery) fn repo(&self) -> &'a str {
        match (
            self.text("repoURL", Some("/syncSource/repoURL")),
            self.position,
        ) {
            ("", Position::Hydrator) => string(self.value, "/drySource/repoURL"),
            (repo, _) => repo,
        }
    }

    pub(in crate::commands::delivery) fn path(&self) -> &'a str {
        self.text("path", Some("/syncSource/path"))
    }

    pub(in crate::commands::delivery) fn chart(&self) -> &'a str {
        self.text("chart", None)
    }

    pub(in crate::commands::delivery) fn target(&self) -> &'a str {
        self.text("targetRevision", Some("/syncSource/targetBranch"))
    }

    /// The field that holds its target revision.
    pub(in crate::commands::delivery) fn revision_field(&self) -> &'static str {
        match self.position {
            Position::Hydrator => "targetBranch",
            _ => "targetRevision",
        }
    }

    /// The name other sources use for this one.
    pub(super) fn reference(&self) -> &'a str {
        self.text("ref", None)
    }

    /// Where the source is configured, such as `spec.sources[1]`.
    pub(in crate::commands::delivery) fn field(&self) -> String {
        match self.position {
            Position::Hydrator => "spec.sourceHydrator.syncSource".into(),
            Position::Single => "spec.source".into(),
            Position::Listed(index) => format!("spec.sources[{index}]"),
        }
    }

    /// Helm files in another source, each with the field that names it.
    pub(super) fn referenced_files(&self) -> Vec<(String, &'a str)> {
        let field = self.field();
        let files = items(self.value, "/helm/valueFiles")
            .iter()
            .enumerate()
            .map(|(index, file)| {
                (
                    format!("{field}.helm.valueFiles[{index}]"),
                    string(file, ""),
                )
            });
        let parameters = items(self.value, "/helm/fileParameters")
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let field = format!("{field}.helm.fileParameters[{index}].path");
                (field, string(file, "/path"))
            });
        files
            .chain(parameters)
            .filter(|(_, file)| file.starts_with('$'))
            .collect()
    }

    /// Argo CD takes only files for other sources from a reference without a path.
    pub(super) fn renders(&self) -> bool {
        self.reference().is_empty() || !self.path().is_empty() || !self.chart().is_empty()
    }

    /// What a revision is a revision of.
    pub(super) fn origin(&self) -> (&'a str, &'a str, &'a str) {
        (self.repo(), self.path(), self.chart())
    }

    pub(super) fn label(&self) -> String {
        let repo = repository(self.repo());
        if !self.chart().is_empty() {
            format!("{repo} (chart {})", self.chart())
        } else if !self.renders() {
            format!("{repo} (values only)")
        } else {
            repo
        }
    }
}
