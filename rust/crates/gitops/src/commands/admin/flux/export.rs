//! Files for the repository that owns the Flux installation. They hold only what the cluster
//! reports. What needs a download or a credential is a step for a person.
mod manifests;

use super::controllers::{self, Controllers};
use super::objects::{KUSTOMIZE, OPERATOR, Objects, SOURCE};
use super::version::{self, Version};
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::delivery::redact::without_credentials;
use crate::models::{
    AppError, AppErrorKind, FluxAdminExport, FluxAdminExportRequest, FluxExportFile,
    FluxExportPurpose,
};
use kube::Client;
use manifests::{Copied, copy};

const KINDS: &[(&str, &str)] = &[
    (OPERATOR, "FluxInstance"),
    (KUSTOMIZE, "Kustomization"),
    (SOURCE, "GitRepository"),
    (SOURCE, "OCIRepository"),
    (SOURCE, "Bucket"),
];

/// The components `flux install` picks on its own.
const DEFAULT_COMPONENTS: [&str; 4] = [
    "source-controller",
    "kustomize-controller",
    "helm-controller",
    "notification-controller",
];

/// What was found, and the answer as it grows.
struct Draft<'a> {
    purpose: FluxExportPurpose,
    version: Option<Version>,
    /// Where Flux runs, or will run.
    namespace: &'a str,
    controllers: &'a Controllers,
    objects: &'a Objects,
    export: FluxAdminExport,
}

/// The Kustomization that applies the installation, and its source.
#[derive(Clone, Copy, Default)]
struct Owner<'a> {
    kustomization: Option<&'a FluxObject<'static>>,
    source: Option<&'a FluxObject<'static>>,
}

pub(super) async fn prepare(
    client: &Client,
    request: &FluxAdminExportRequest,
    namespaces: &[String],
) -> Result<FluxAdminExport, AppError> {
    let upgrade = request.purpose == FluxExportPurpose::Upgrade;
    let version = version::requested(request.version.as_deref(), upgrade)?;
    let controllers = Controllers::read(client, namespaces).await?;
    let objects = Objects::read(client, &request.cluster_context, KINDS, namespaces).await?;
    let mut draft = Draft {
        purpose: request.purpose,
        version,
        namespace: namespaces
            .first()
            .map_or(super::gate::USUAL_NAMESPACE, String::as_str),
        controllers: &controllers,
        objects: &objects,
        export: FluxAdminExport {
            purpose: request.purpose,
            repository: None,
            files: Vec::new(),
            steps: Vec::new(),
            notices: vec!["KubeCove does not apply or push this change.".to_owned()],
        },
    };
    draft.report_gaps(namespaces);
    if let Some(instance) = objects.of("FluxInstance").first() {
        draft.namespace = instance
            .reference
            .namespace
            .as_deref()
            .unwrap_or(draft.namespace);
        draft.operator(instance);
        return Ok(draft.export);
    }
    let release = controllers
        .workloads
        .iter()
        .find_map(|workload| workload.helm_release.as_deref());
    if let Some(release) = release {
        draft.helm(release);
        return Ok(draft.export);
    }
    if upgrade && controllers.workloads.is_empty() {
        return Err(AppError::new(
            "No Flux controller was found, so there is nothing to upgrade.",
            AppErrorKind::NotFound,
        ));
    }
    draft.manifests()?;
    Ok(draft.export)
}

impl<'a> Draft<'a> {
    fn step(&mut self, text: impl Into<String>) {
        self.export.steps.push(text.into());
    }

    fn notice(&mut self, text: impl Into<String>) {
        self.export.notices.push(text.into());
    }

    fn report_gaps(&mut self, namespaces: &[String]) {
        if !self.objects.complete(OPERATOR, "FluxInstance") {
            self.notice(
                "FluxInstances could not be read. If Flux Operator manages this installation, change its FluxInstance and do not use these files.",
            );
        }
        if !self.controllers.gaps.is_empty() {
            self.notice(
                "Not every Flux controller could be read, so these files can miss a component or a flag.",
            );
        }
        if namespaces.len() > 1 {
            self.notice(format!(
                "Flux controllers run in {}. The files are for one installation.",
                namespaces.join(", ")
            ));
        }
        if self.version.is_some() {
            self.notice("KubeCove did not check that this Flux version exists.");
        }
    }

    /// Follows the labels that kustomize-controller puts on everything it applies.
    fn owner(&self, applied_by: Option<(&str, &str)>) -> Owner<'a> {
        let objects = self.objects;
        let Some(kustomization) =
            applied_by.and_then(|(namespace, name)| objects.find("Kustomization", namespace, name))
        else {
            return Owner::default();
        };
        let source = super::references::of(kustomization)
            .into_iter()
            .find(super::references::Reference::is_source)
            .and_then(|used| objects.find(used.kind, used.namespace, used.name));
        Owner {
            kustomization: Some(kustomization),
            source,
        }
    }

    /// The folder of the Flux files: a folder named as the namespace, in the path the
    /// Kustomization applies, as `flux bootstrap` writes it.
    fn folder(&mut self, path: Option<&str>) -> String {
        match path.map(relative) {
            Some(Some(path)) if path.is_empty() => self.namespace.to_owned(),
            Some(Some(path)) => format!("{path}/{}", self.namespace),
            _ => {
                self.notice(
                    "Nothing in the cluster says which folder of the repository holds Flux, so the paths start at its root.",
                );
                self.namespace.to_owned()
            }
        }
    }

    /// Notices what a copied object leaves out.
    fn report_copy(&mut self, title: &str, copied: &Copied) {
        if !copied.omitted.is_empty() {
            self.notice(format!(
                "{title} also sets {}, which the file does not copy. Keep it from the current file.",
                copied.omitted.join(", ")
            ));
        }
        if !copied.redacted.is_empty() {
            self.notice(format!(
                "{title} has an address with a user, password or query in {}. The file leaves that part out.",
                copied.redacted.join(", ")
            ));
        }
    }

    fn require_secrets(&mut self, object: &FluxObject<'_>, paths: &[&str]) {
        let namespace = object.reference.namespace.as_deref().unwrap_or_default();
        for name in manifests::secrets(&object.data, paths) {
            self.step(format!(
                "Create Secret {namespace}/{name} in the cluster. KubeCove does not read or export it."
            ));
        }
    }

    fn warn_if_older(&mut self, running: Option<&str>) {
        let running = running.and_then(|text| {
            // `lastAppliedRevision` is `v2.8.0@sha256:...`.
            Version::parse(text.split('@').next().unwrap_or(text))
        });
        let Some(running) = running else {
            return;
        };
        let older = self
            .version
            .as_ref()
            .filter(|version| version.older_than(&running))
            .map(|version| version.text.clone());
        if let Some(older) = older {
            self.notice(format!(
                "Flux {older} is older than {}, which runs now. Check that its CRDs still serve every stored version.",
                running.text
            ));
        }
    }

    /// Flux Operator installs what a `FluxInstance` asks for, so that object is the only file.
    fn operator(&mut self, instance: &'a FluxObject<'static>) {
        let label = |key: &str| {
            let labels = instance.metadata.labels.as_ref()?;
            labels.get(key).map(String::as_str)
        };
        let owner = self.owner(
            label("kustomize.toolkit.fluxcd.io/namespace")
                .zip(label("kustomize.toolkit.fluxcd.io/name")),
        );
        self.export.repository = owner
            .source
            .and_then(address)
            .or_else(|| instance.text("/spec/sync/url").map(without_credentials));
        if owner.source.is_none() {
            let text = if self.export.repository.is_some() {
                "Nothing in the cluster says which repository declares the FluxInstance. The one shown is the repository it syncs."
            } else {
                "Nothing in the cluster says which repository declares the FluxInstance."
            };
            self.notice(text);
        }
        let folder = self.folder(
            owner
                .kustomization
                .and_then(|kustomization| kustomization.text("/spec/path"))
                .or_else(|| instance.text("/spec/sync/path")),
        );
        self.warn_if_older(instance.text("/status/lastAppliedRevision"));

        let (content, copied) = manifests::instance(instance, self.version.as_ref());
        let title = instance.title();
        self.report_copy(&title, &copied);
        self.export.files.push(FluxExportFile {
            path: format!("{folder}/flux-instance.yaml"),
            content,
        });
        if self.purpose == FluxExportPurpose::Upgrade {
            self.notice("The running Flux Operator must support this Flux version. Upgrade the operator first if it does not.");
            self.step("Compare the file with the one that declares the FluxInstance now. If that has another path, change it there.");
            self.step("Commit the file to the owning repository.");
            self.step("Open a review there. Flux Operator applies it after the merge.");
            return;
        }
        self.step(
            "Install Flux Operator in the cluster. Its own files are not part of this export.",
        );
        self.require_secrets(
            instance,
            &[
                "/spec/sync/pullSecret",
                "/spec/distribution/imagePullSecret",
                "/spec/distribution/artifactPullSecret",
            ],
        );
        self.step("Commit the file to the owning repository and open a review there.");
        self.step("Apply the merged file. Flux Operator then installs Flux and starts the sync.");
        self.recovery_notice();
    }

    fn helm(&mut self, release: &str) {
        let release = if release.is_empty() {
            "a Helm release".to_owned()
        } else {
            format!("Helm release {release}")
        };
        self.notice(format!(
            "{release} installs the Flux controllers, so there is no manifest to export."
        ));
        self.step("Supply the chart version that contains the Flux version you want. KubeCove does not look it up.");
        self.step("Change the version and values where that release is declared, and open a review there.");
        self.recovery_notice();
    }

    /// An installation as `flux bootstrap` lays it out.
    fn manifests(&mut self) -> Result<(), AppError> {
        if self
            .version
            .as_ref()
            .is_some_and(|version| !version.exact())
        {
            return Err(AppError::new(
                "Without Flux Operator the Flux version must be exact, such as 2.8.1.",
                AppErrorKind::Validation,
            ));
        }
        let controllers = self.controllers;
        let owner = self.owner(controllers::agreed(controllers.workloads.iter().map(
            |workload| {
                let (namespace, name) = workload.applied_by.as_ref()?;
                Some((namespace.as_str(), name.as_str()))
            },
        )));
        self.export.repository = owner.source.and_then(address);
        let folder = self.folder(
            owner
                .kustomization
                .and_then(|kustomization| kustomization.text("/spec/path")),
        );
        let running = controllers::agreed(
            controllers
                .workloads
                .iter()
                .map(|workload| workload.distribution.as_deref()),
        );
        self.warn_if_older(running);
        self.components(&folder, running);
        if self.purpose == FluxExportPurpose::Upgrade {
            self.step("Compare the new file with the current one. Keep kustomization.yaml and gotk-sync.yaml as they are.");
            self.step("Commit gotk-components.yaml to the owning repository and open a review there. Flux applies it after the merge.");
            if self.export.repository.is_none() {
                self.missing_repository();
            }
            return Ok(());
        }

        let (kustomization, unread) = manifests::kustomization(controllers);
        self.export.files.push(FluxExportFile {
            path: format!("{folder}/kustomization.yaml"),
            content: kustomization,
        });
        if !unread.is_empty() {
            self.notice(format!(
                "The tenant flags of {} could not be read, so kustomization.yaml does not set them.",
                unread.join(", ")
            ));
        }
        if !controllers.workloads.is_empty() {
            self.notice("kustomization.yaml has the tenant flags that run now. Copy any other patch from the current file.");
        }
        self.sync(owner, &folder);
        self.step("Commit the files to the owning repository and open a review there.");
        self.step("Apply gotk-components.yaml, then the Secrets, then gotk-sync.yaml. Flux applies the rest from the repository.");
        self.recovery_notice();
        Ok(())
    }

    /// `gotk-components.yaml` comes from the Flux release, so it is a step and never a file.
    fn components(&mut self, folder: &str, running: Option<&str>) {
        self.notice(
            "gotk-components.yaml is missing here. It belongs to the Flux release, and KubeCove downloads nothing.",
        );
        let version = self
            .version
            .clone()
            .or_else(|| running.and_then(Version::parse).filter(Version::exact));
        let version = if let Some(version) = version {
            version.text
        } else {
            self.step("Choose the Flux version and put it in place of VERSION below.");
            "VERSION".to_owned()
        };
        let runs = |name: &str| {
            self.controllers
                .workloads
                .iter()
                .any(|workload| workload.component == name)
        };
        let mut options = String::new();
        if !self.controllers.workloads.is_empty() {
            let (usual, extra): (Vec<&str>, Vec<&str>) = super::controllers::COMPONENTS
                .into_iter()
                .filter(|name| runs(name))
                .partition(|name| DEFAULT_COMPONENTS.contains(name));
            if !usual.is_empty() && usual.len() < DEFAULT_COMPONENTS.len() {
                options = format!(" --components={}", usual.join(","));
            }
            if !extra.is_empty() {
                options = format!("{options} --components-extra={}", extra.join(","));
            }
        }
        self.step(format!(
            "Run in a checkout of the repository: flux install --version=v{version} --namespace={}{options} --export > {folder}/gotk-components.yaml",
            self.namespace
        ));
    }

    /// `gotk-sync.yaml`: the source and the Kustomization that applies the installation.
    fn sync(&mut self, owner: Owner<'a>, folder: &str) {
        let (Some(kustomization), Some(source)) = (owner.kustomization, owner.source) else {
            self.missing_repository();
            self.step(format!(
                "Write {folder}/gotk-sync.yaml with that source and a Kustomization for the path."
            ));
            return;
        };
        let from = copy(source, manifests::SOURCE_FIELDS);
        let applies = copy(kustomization, manifests::KUSTOMIZATION_FIELDS);
        self.report_copy(&source.title(), &from);
        self.report_copy(&kustomization.title(), &applies);
        self.export.files.push(FluxExportFile {
            path: format!("{folder}/gotk-sync.yaml"),
            content: manifests::documents(&[&from.object, &applies.object]),
        });
        self.require_secrets(
            source,
            &[
                "/spec/secretRef/name",
                "/spec/certSecretRef/name",
                "/spec/proxySecretRef/name",
                "/spec/verify/secretRef/name",
            ],
        );
        self.require_secrets(kustomization, &["/spec/decryption/secretRef/name"]);
    }

    fn missing_repository(&mut self) {
        self.notice("Nothing in the cluster names the repository that owns Flux.");
        self.step("Supply the address, branch and path of the owning repository, and a Secret if it needs a credential.");
    }

    fn recovery_notice(&mut self) {
        if self.purpose == FluxExportPurpose::Recovery {
            self.notice("Flux brings back what its repositories declare. Secrets and data made another way need their own backup.");
        }
    }
}

/// The address of a source, safe to show.
fn address(source: &FluxObject<'_>) -> Option<String> {
    source
        .text("/spec/url")
        .or_else(|| source.text("/spec/endpoint"))
        .map(without_credentials)
}

/// `path` relative to the repository, or `None` when it leaves the repository or holds a character
/// that a shell or Windows reads differently. It becomes part of a command and of a file name.
fn relative(path: &str) -> Option<String> {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    parts
        .iter()
        .all(|part| {
            *part != ".."
                && !part.starts_with('-')
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        })
        .then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::relative;

    #[test]
    fn a_path_from_the_cluster_cannot_leave_the_repository_or_run_a_command() {
        assert_eq!(relative("./clusters/one/").as_deref(), Some("clusters/one"));
        assert_eq!(relative("./").as_deref(), Some(""));
        for path in ["../other", "clusters/$(id)", "a b", "a\\b", "-rf"] {
            assert_eq!(relative(path), None, "{path}");
        }
    }
}
