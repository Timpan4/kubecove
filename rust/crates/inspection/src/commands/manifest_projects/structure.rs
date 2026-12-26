//! What each file of a project is, which entries it has and which files each of them reads.
use super::objects::{group_of, object_ref};
use super::project::{KUSTOMIZATION_NAMES, PathRefusal, ProjectFiles, directory, is_below, join};
use super::yaml::{Document, field_line, origin, parse_documents};
use crate::commands::helpers::YamlBudget;
use crate::models::{
    ManifestDiagnostic, ManifestEntryKind, ManifestEntryRef, ManifestFileRole, ManifestFileUse,
    ManifestProjectEntry, ManifestProjectFile, ManifestReference, ManifestReferenceState,
    PlanItemOrigin, PlanObjectRef,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Every YAML file outside chart templates, parsed once.
type Documents = BTreeMap<String, (Vec<Document>, Vec<ManifestDiagnostic>)>;

/// A Flux or Argo CD object in the project, and the project paths it names.
#[derive(Debug, Clone)]
pub(super) struct SourceObject {
    pub object: PlanObjectRef,
    pub origin: PlanItemOrigin,
    /// Values files that exist in the project, in override order.
    pub values: Vec<SourcePath>,
    /// A directory with files in the project.
    pub directory: Option<SourcePath>,
}

/// A project path that a source names. Only the path was matched.
#[derive(Debug, Clone)]
pub(super) struct SourcePath {
    pub path: String,
    /// The repository the source reads it from, when the project says so. Without credentials.
    pub repository: Option<String>,
}

impl SourceObject {
    fn reads(&self, path: &str) -> bool {
        self.values.iter().any(|file| file.path == path)
    }
}

pub(super) struct Structure {
    pub entries: Vec<ManifestProjectEntry>,
    pub files: Vec<ManifestProjectFile>,
    pub references: Vec<ManifestReference>,
    pub sources: Vec<SourceObject>,
    /// Files of the `Manifests` entry, sorted.
    pub manifests: Vec<String>,
    pub documents: Documents,
    /// Files and directories each kustomization names directly.
    kustomizations: BTreeMap<String, Named>,
}

#[derive(Default)]
struct Named {
    file: String,
    files: BTreeSet<String>,
    directories: BTreeSet<String>,
    /// Files listed as objects rather than as patches or generator sources.
    objects: BTreeSet<String>,
}

pub(super) fn structure(files: &ProjectFiles) -> Structure {
    let charts: BTreeSet<String> = files
        .iter()
        .filter(|(path, _)| file_name(path) == "Chart.yaml")
        .map(|(path, _)| directory(path).to_owned())
        .collect();
    // One limit for the whole project.
    let mut budget = YamlBudget::default();
    let documents = parse_all(files, &charts, &mut budget);
    let mut references = Vec::new();
    let mut kustomizations = BTreeMap::new();
    for (path, text) in files.iter() {
        let place = directory(path);
        if files.kustomization(place).as_deref() == Some(path) {
            let named =
                read_kustomization(files, path, text, &documents, &mut references, &mut budget);
            kustomizations.insert(place.to_owned(), named);
        }
    }
    let sources = read_sources(files, &documents, &mut references);
    let named: BTreeSet<&String> = kustomizations
        .values()
        .flat_map(|named| &named.files)
        .collect();
    let manifests: Vec<String> = documents
        .iter()
        .filter(|(path, (documents, diagnostics))| {
            !KUSTOMIZATION_NAMES.contains(&file_name(path))
                && !named.contains(path)
                && !charts.iter().any(|chart| is_below(path, chart))
                && if documents.is_empty() {
                    !diagnostics.is_empty()
                } else {
                    documents
                        .iter()
                        .any(|document| looks_like_object(&document.value))
                }
        })
        .map(|(path, _)| path.clone())
        .collect();
    let mut structure = Structure {
        entries: Vec::new(),
        files: Vec::new(),
        references,
        sources,
        manifests,
        documents,
        kustomizations,
    };
    structure.entries = structure.list_entries(files, &charts);
    structure.files = files
        .iter()
        .map(|(path, text)| structure.describe(path, text, &charts))
        .collect();
    structure
}

impl Structure {
    /// Every file a Kustomize entry reads, through its bases and components.
    pub(super) fn closure(&self, entry: &str) -> BTreeSet<&str> {
        let mut seen = BTreeSet::new();
        let mut files = BTreeSet::new();
        let mut waiting = vec![entry];
        while let Some(place) = waiting.pop() {
            if !seen.insert(place) {
                continue;
            }
            if let Some(named) = self.kustomizations.get(place) {
                files.insert(named.file.as_str());
                files.extend(named.files.iter().map(String::as_str));
                waiting.extend(named.directories.iter().map(String::as_str));
            }
        }
        files
    }

    fn list_entries(
        &self,
        files: &ProjectFiles,
        charts: &BTreeSet<String>,
    ) -> Vec<ManifestProjectEntry> {
        let bases: BTreeSet<&String> = self
            .kustomizations
            .iter()
            .flat_map(|(place, named)| named.directories.iter().filter(move |base| *base != place))
            .collect();
        let entry = |kind, path: &str, label: String, used_by_entry, file_count: usize| {
            ManifestProjectEntry {
                entry: ManifestEntryRef {
                    kind,
                    path: path.to_owned(),
                },
                label,
                used_by_entry,
                file_count: u32::try_from(file_count).unwrap_or(u32::MAX),
            }
        };
        let mut entries: Vec<_> = self
            .kustomizations
            .keys()
            .map(|place| {
                let label = match file_name(place) {
                    "" => "Kustomize",
                    name => name,
                };
                entry(
                    ManifestEntryKind::Kustomize,
                    place,
                    label.to_owned(),
                    bases.contains(place),
                    self.closure(place).len(),
                )
            })
            .collect();
        entries.sort_by_key(|entry| entry.used_by_entry);
        for chart in charts {
            let name = self
                .documents
                .get(&join(chart, "Chart.yaml"))
                .and_then(|(documents, _)| documents.first()?.value.get("name")?.as_str())
                .unwrap_or(file_name(chart));
            let count = files
                .iter()
                .filter(|(path, _)| is_below(path, chart))
                .count();
            entries.push(entry(
                ManifestEntryKind::HelmChart,
                chart,
                if name.is_empty() { "Chart" } else { name }.to_owned(),
                false,
                count,
            ));
        }
        if !self.manifests.is_empty() {
            entries.push(entry(
                ManifestEntryKind::Manifests,
                "",
                "Manifests".to_owned(),
                false,
                self.manifests.len(),
            ));
        }
        entries
    }

    fn describe(&self, path: &str, text: &str, charts: &BTreeSet<String>) -> ManifestProjectFile {
        // A chart inside another chart owns its own files.
        let chart = charts
            .iter()
            .filter(|chart| is_below(path, chart))
            .max_by_key(|chart| chart.len());
        let objects = self.documents.get(path).is_some_and(|(documents, _)| {
            documents
                .iter()
                .any(|document| looks_like_object(&document.value))
        });
        let name = file_name(path);
        let used = |pick: fn(&Named) -> &BTreeSet<String>| {
            self.kustomizations
                .values()
                .any(|named| pick(named).contains(path))
        };
        let values = name.starts_with("values") && is_yaml(path) && !objects;
        let role = if self.kustomizations.values().any(|named| named.file == path) {
            ManifestFileRole::Kustomization
        } else if let Some(chart) = chart {
            let inner = path[chart.len()..].trim_start_matches('/');
            if inner == "Chart.yaml" {
                ManifestFileRole::HelmChart
            } else if inner.starts_with("templates/") || inner.starts_with("crds/") {
                ManifestFileRole::HelmTemplate
            } else if values {
                ManifestFileRole::HelmValues
            } else {
                ManifestFileRole::Other
            }
        } else if used(|named| &named.objects) {
            ManifestFileRole::Manifest
        } else if used(|named| &named.files) {
            ManifestFileRole::KustomizeInput
        } else if values || self.sources.iter().any(|source| source.reads(path)) {
            ManifestFileRole::HelmValues
        } else if self.manifests.iter().any(|manifest| manifest == path) {
            ManifestFileRole::Manifest
        } else {
            ManifestFileRole::Other
        };
        let mut used_by: Vec<ManifestFileUse> = self
            .entries
            .iter()
            .filter(|entry| match entry.entry.kind {
                ManifestEntryKind::Kustomize => self.closure(&entry.entry.path).contains(path),
                ManifestEntryKind::HelmChart => {
                    // Helm reads only `values.yaml` on its own.
                    chart == Some(&entry.entry.path)
                        && (role != ManifestFileRole::HelmValues || name == "values.yaml")
                        && role != ManifestFileRole::Other
                }
                ManifestEntryKind::Manifests => {
                    self.manifests.iter().any(|manifest| manifest == path)
                }
            })
            .map(|entry| ManifestFileUse::Entry {
                entry: entry.entry.clone(),
            })
            .collect();
        used_by.extend(
            self.sources
                .iter()
                .filter(|source| {
                    source.reads(path)
                        || source.directory.as_ref().is_some_and(|place| {
                            let place = place.path.as_str();
                            self.closure(place).contains(path)
                                || charts.contains(place) && path == join(place, "values.yaml")
                        })
                })
                .map(|source| ManifestFileUse::Object {
                    object: source.object.clone(),
                }),
        );
        ManifestProjectFile {
            path: path.to_owned(),
            role,
            bytes: u32::try_from(text.len()).unwrap_or(u32::MAX),
            used_by,
        }
    }
}

fn parse_all(
    files: &ProjectFiles,
    charts: &BTreeSet<String>,
    budget: &mut YamlBudget,
) -> Documents {
    files
        .iter()
        .filter(|(path, _)| {
            is_yaml(path)
                && !charts.iter().any(|chart| {
                    is_below(path, chart)
                        && path[chart.len()..]
                            .trim_start_matches('/')
                            .starts_with("templates/")
                })
        })
        .map(|(path, text)| (path.to_owned(), parse_documents(path, text, budget)))
        .collect()
}

/// Paths a kustomization names. The renderer reports what it does with them.
const OBJECT_FIELDS: [&str; 3] = ["resources", "bases", "components"];
const FILE_FIELDS: [&str; 5] = [
    "crds",
    "configurations",
    "generators",
    "transformers",
    "validators",
];

fn read_kustomization(
    files: &ProjectFiles,
    path: &str,
    text: &str,
    documents: &Documents,
    references: &mut Vec<ManifestReference>,
    budget: &mut YamlBudget,
) -> Named {
    let mut named = Named {
        file: path.to_owned(),
        ..Named::default()
    };
    // `Kustomization` has no extension, so it is not among the parsed files.
    let parsed = match documents.get(path) {
        Some((documents, _)) => documents.clone(),
        None => parse_documents(path, text, budget).0,
    };
    let Some(document) = parsed.first() else {
        return named;
    };
    let place = directory(path);
    for (field, target) in kustomize_paths(&document.value) {
        let from = origin(path, item_line(text, document.line, field, target));
        let mut reference = ManifestReference {
            from,
            field: field.to_owned(),
            target: redacted_target(target),
            state: ManifestReferenceState::Resolved,
            reason: None,
        };
        match ProjectFiles::resolve(place, target) {
            Ok(file) if files.contains(&file) => {
                if OBJECT_FIELDS.contains(&field) {
                    named.objects.insert(file.clone());
                }
                named.files.insert(file);
            }
            Ok(place) if files.kustomization(&place).is_some() => {
                named.directories.insert(place);
            }
            Ok(_) => {
                reference.state = ManifestReferenceState::Missing;
                reference.reason = Some(format!("{target} is not in this project."));
            }
            Err(PathRefusal::OutsideProject) => {
                reference.state = ManifestReferenceState::Refused;
                reference.reason = Some("This path leaves the project.".to_owned());
            }
            Err(PathRefusal::Remote) => {
                reference.state = ManifestReferenceState::Refused;
                reference.reason =
                    Some("This resource is remote. KubeCove does not fetch it.".to_owned());
            }
        }
        references.push(reference);
    }
    named
}

fn kustomize_paths(value: &Value) -> Vec<(&'static str, &str)> {
    let mut paths = Vec::new();
    for field in OBJECT_FIELDS.into_iter().chain(FILE_FIELDS) {
        paths.extend(strings(value.get(field)).map(|path| (field, path)));
    }
    // An entry is a path or an inline patch, and only a patch has a line break or a colon.
    paths.extend(
        strings(value.get("patchesStrategicMerge"))
            .filter(|text| !text.contains(['\n', ':']))
            .map(|path| ("patchesStrategicMerge", path)),
    );
    for field in ["patches", "patchesJson6902", "replacements"] {
        paths.extend(
            items(value.get(field))
                .filter_map(|item| item.get("path")?.as_str())
                .map(|path| (field, path)),
        );
    }
    for field in ["configMapGenerator", "secretGenerator"] {
        for generator in items(value.get(field)) {
            // `key=path` renames the key.
            paths.extend(
                strings(generator.get("files"))
                    .map(|file| (field, file.split_once('=').map_or(file, |(_, path)| path))),
            );
            paths.extend(strings(generator.get("envs")).map(|path| (field, path)));
            paths.extend(
                generator
                    .get("env")
                    .and_then(Value::as_str)
                    .map(|path| (field, path)),
            );
        }
    }
    paths
}

fn items(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = &str> {
    items(value).filter_map(Value::as_str)
}

fn read_sources(
    files: &ProjectFiles,
    documents: &Documents,
    references: &mut Vec<ManifestReference>,
) -> Vec<SourceObject> {
    let mut sources = Vec::new();
    for (path, (parsed, _)) in documents {
        for document in parsed {
            let Some(object) = object_ref(&document.value) else {
                continue;
            };
            let (values, place) = match (group_of(&object.api_version), object.kind.as_str()) {
                ("helm.toolkit.fluxcd.io", "HelmRelease") => {
                    flux_release(&document.value, documents, &object)
                }
                ("kustomize.toolkit.fluxcd.io", "Kustomization") => {
                    let place = document.value.pointer("/spec/path").and_then(Value::as_str);
                    let reference = document.value.pointer("/spec/sourceRef");
                    let place = place.map(|place| NamedPath {
                        field: "spec.path",
                        target: place.to_owned(),
                        repository: flux_repository(documents, &object, reference),
                    });
                    (Vec::new(), place)
                }
                ("argoproj.io", "Application") => argo_source(&document.value),
                _ => continue,
            };
            let text = files.get(path).unwrap_or_default();
            let mut resolve = |named: &NamedPath, directory: bool| {
                let (field, target) = (named.field, named.target.as_str());
                // Both controllers read a leading slash as the root of the repository.
                let resolved = ProjectFiles::resolve("", target.trim_start_matches('/')).ok();
                let found = resolved.filter(|path| {
                    if directory {
                        files.has_directory(path)
                    } else {
                        files.contains(path)
                    }
                });
                references.push(ManifestReference {
                    from: origin(path, item_line(text, document.line, field, target)),
                    field: field.to_owned(),
                    target: redacted_target(target),
                    state: if found.is_some() {
                        ManifestReferenceState::Resolved
                    } else {
                        ManifestReferenceState::Missing
                    },
                    reason: Some(if found.is_some() {
                        "Matched by its path. The repository was not compared.".to_owned()
                    } else {
                        "This path is not in this project. It can be in another repository."
                            .to_owned()
                    }),
                });
                found.map(|path| SourcePath {
                    path,
                    repository: named.repository.clone(),
                })
            };
            let values = values
                .iter()
                .filter_map(|named| resolve(named, false))
                .collect();
            let place = place.and_then(|named| resolve(&named, true));
            sources.push(SourceObject {
                object,
                origin: origin(path, document.line),
                values,
                directory: place,
            });
        }
    }
    sources
}

/// A path as a source writes it.
struct NamedPath {
    field: &'static str,
    target: String,
    repository: Option<String>,
}

type SourcePaths = (Vec<NamedPath>, Option<NamedPath>);

/// The URL of a Flux `sourceRef`, when the project defines that source and only one URL fits.
fn flux_repository(
    documents: &Documents,
    owner: &PlanObjectRef,
    reference: Option<&Value>,
) -> Option<String> {
    let text = |field: &str| reference?.get(field)?.as_str();
    let (kind, name) = (text("kind")?, text("name")?);
    let namespace = text("namespace").or(owner.namespace.as_deref());
    let mut found = documents
        .values()
        .flat_map(|(documents, _)| documents)
        .filter(|document| {
            object_ref(&document.value).is_some_and(|object| {
                group_of(&object.api_version) == "source.toolkit.fluxcd.io"
                    && object.kind == kind
                    && object.name == name
                    && (namespace.is_none()
                        || object.namespace.is_none()
                        || object.namespace.as_deref() == namespace)
            })
        })
        .map(|document| repository(document.value.pointer("/spec/url")));
    let first = found.next()??;
    found
        .all(|other| other.as_ref() == Some(&first))
        .then_some(first)
}

/// One form for the URLs of one repository, without its credentials. `None` when it is a template.
fn repository(url: Option<&Value>) -> Option<String> {
    let url = url?.as_str()?.trim().to_ascii_lowercase();
    if url.contains("${") || url.contains("{{") {
        return None;
    }
    let (place, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        // `git@host:path`
        None => url.split_once(':')?,
    };
    let host = place.rsplit('@').next()?;
    let host = [":22", ":80", ":443"]
        .iter()
        .find_map(|port| host.strip_suffix(port))
        .unwrap_or(host);
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}"))
}

fn flux_release(value: &Value, documents: &Documents, object: &PlanObjectRef) -> SourcePaths {
    let spec = value.pointer("/spec/chart/spec");
    let repository = flux_repository(
        documents,
        object,
        spec.and_then(|spec| spec.get("sourceRef")),
    );
    let field = "spec.chart.spec.valuesFiles";
    let values = strings(spec.and_then(|spec| spec.get("valuesFiles")))
        .map(|file| NamedPath {
            field,
            target: file.to_owned(),
            repository: repository.clone(),
        })
        .collect();
    // A chart from a Git or Bucket source is a path. A repository chart is a plain name.
    let chart = spec
        .and_then(|spec| spec.get("chart"))
        .and_then(Value::as_str)
        .filter(|chart| chart.contains('/'))
        .map(|chart| NamedPath {
            field: "spec.chart.spec.chart",
            target: chart.to_owned(),
            repository,
        });
    (values, chart)
}

fn argo_source(value: &Value) -> SourcePaths {
    let mut values = Vec::new();
    let mut place = None;
    let sources: Vec<&Value> = value
        .pointer("/spec/source")
        .into_iter()
        .chain(items(value.pointer("/spec/sources")))
        .collect();
    for source in &sources {
        let path = source.get("path").and_then(Value::as_str);
        let own = repository(source.get("repoURL"));
        for file in strings(source.pointer("/helm/valueFiles")) {
            let (target, repository) = if let Some(file) = file.strip_prefix('$') {
                // `$ref/path` is the root of another source.
                let (name, path) = file.split_once('/').unwrap_or((file, ""));
                let other = sources
                    .iter()
                    .find(|source| source.get("ref").and_then(Value::as_str) == Some(name));
                let url = other.and_then(|source| repository(source.get("repoURL")));
                (path.to_owned(), url)
            } else if file.starts_with('/') {
                (file.to_owned(), own.clone())
            } else {
                (join(path.unwrap_or_default(), file), own.clone())
            };
            values.push(NamedPath {
                field: "spec.source.helm.valueFiles",
                target,
                repository,
            });
        }
        place = place.or(path.map(|path| NamedPath {
            field: "spec.source.path",
            target: path.to_owned(),
            repository: own,
        }));
    }
    (values, place)
}

/// The line of a list item or value below `field`, or the line of the field.
fn item_line(text: &str, document_line: u32, field: &str, target: &str) -> u32 {
    let start = field_line(text, document_line, field);
    let last = target.rsplit('/').next().unwrap_or(target);
    text.lines()
        .enumerate()
        .skip(start.saturating_sub(1) as usize)
        .find(|(_, line)| line.contains(target) || !last.is_empty() && line.contains(last))
        .map_or(start, |(index, _)| {
            u32::try_from(index + 1).unwrap_or(start)
        })
}

/// A remote reference can carry credentials in its URL.
fn redacted_target(target: &str) -> String {
    crate::models::redact_sensitive_detail(target)
}

/// One of the two fields is enough, so that an object without the other gets a diagnostic.
pub(super) fn looks_like_object(value: &Value) -> bool {
    value.get("kind").is_some_and(Value::is_string)
        || value.get("apiVersion").is_some_and(Value::is_string)
}

fn is_yaml(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    matches!(extension, Some("yaml" | "yml" | "json"))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PlanInputFile;

    fn project(files: &[(&str, &str)]) -> ProjectFiles {
        ProjectFiles::new(
            files
                .iter()
                .map(|(path, content)| PlanInputFile {
                    path: (*path).into(),
                    content: (*content).into(),
                })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn a_shared_values_file_names_every_release_it_can_establish() {
        let files = project(&[
            ("charts/web/Chart.yaml", "name: web\n"),
            ("charts/web/values.yaml", "a: 1\n"),
            ("shared/values.yaml", "a: 2\n"),
            (
                "flux.yaml",
                "apiVersion: helm.toolkit.fluxcd.io/v2\nkind: HelmRelease\nmetadata: {name: web}\nspec:\n  chart:\n    spec:\n      chart: ./charts/web\n      valuesFiles: [shared/values.yaml]\n",
            ),
            (
                "argo.yaml",
                "apiVersion: argoproj.io/v1alpha1\nkind: Application\nmetadata: {name: web}\nspec:\n  source:\n    path: charts/web\n    helm:\n      valueFiles: [../../shared/values.yaml, gone.yaml]\n",
            ),
        ]);
        let structure = structure(&files);
        let shared = structure
            .files
            .iter()
            .find(|file| file.path == "shared/values.yaml")
            .unwrap();
        assert_eq!(shared.role, ManifestFileRole::HelmValues);
        assert_eq!(shared.used_by.len(), 2);
        assert!(structure.references.iter().any(|reference| {
            reference.state == ManifestReferenceState::Missing
                && reference.target.ends_with("gone.yaml")
        }));
    }

    #[test]
    fn one_repository_has_one_form_and_never_keeps_its_credentials() {
        let read = |url: &str| repository(Some(&Value::from(url)));
        for url in [
            "https://github.com/example/shop",
            "https://user:hunter2@github.com/Example/shop.git",
            "ssh://git@github.com:22/example/shop.git",
            "git@github.com:example/shop.git",
        ] {
            assert_eq!(
                read(url).as_deref(),
                Some("github.com/example/shop"),
                "{url}"
            );
        }
        for url in ["", "https://github.com", "https://${HOST}/example/shop"] {
            assert_eq!(read(url), None, "{url}");
        }
    }

    #[test]
    fn plain_manifests_exclude_what_overlays_and_charts_own() {
        let object = "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n";
        let files = project(&[
            ("base/kustomization.yaml", "resources: [a.yaml]\n"),
            ("base/a.yaml", object),
            (
                "dev/kustomization.yaml",
                "resources: [../base]\npatches: [{path: p.yaml}]\n",
            ),
            ("dev/p.yaml", object),
            ("plain/b.yaml", object),
            ("plain/compose.yaml", "services: {}\n"),
            ("chart/Chart.yaml", "name: c\n"),
            ("chart/crds/c.yaml", object),
        ]);
        let structure = structure(&files);
        assert_eq!(structure.manifests, ["plain/b.yaml"]);
        let entries: Vec<_> = structure
            .entries
            .iter()
            .map(|entry| (entry.entry.path.as_str(), entry.used_by_entry))
            .collect();
        assert_eq!(
            entries,
            [
                ("dev", false),
                ("base", true),
                ("chart", false),
                ("", false)
            ]
        );
        assert_eq!(structure.closure("dev").len(), 4);
    }
}
