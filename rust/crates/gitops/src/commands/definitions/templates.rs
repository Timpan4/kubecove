//! Starting points for a new definition. `draft` reports every placeholder that is left.
use crate::models::{AppError, DefinitionTemplate, DeliveryProvider, PlanInputFile};

const APPLICATION: &str = "\
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: <name>
  namespace: argocd
spec:
  project: <project>
  source:
    repoURL: <repository>
    path: <path>
    targetRevision: <revision>
  destination:
    server: https://kubernetes.default.svc
    namespace: <namespace>
";

const CHART_APPLICATION: &str = "\
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: <name>
  namespace: argocd
spec:
  project: <project>
  source:
    repoURL: <chart repository>
    chart: <chart>
    targetRevision: <version>
    helm:
      valuesObject: {}
  destination:
    server: https://kubernetes.default.svc
    namespace: <namespace>
";

const APPLICATION_SET: &str = "\
apiVersion: argoproj.io/v1alpha1
kind: ApplicationSet
metadata:
  name: <name>
  namespace: argocd
spec:
  generators:
    - list:
        elements:
          - tenant: <tenant>
  template:
    metadata:
      name: '{{tenant}}'
    spec:
      project: <project>
      source:
        repoURL: <repository>
        path: <path>/{{tenant}}
        targetRevision: <revision>
      destination:
        server: https://kubernetes.default.svc
        namespace: '{{tenant}}'
";

const APP_PROJECT: &str = "\
apiVersion: argoproj.io/v1alpha1
kind: AppProject
metadata:
  name: <name>
  namespace: argocd
spec:
  sourceRepos:
    - <repository>
  destinations:
    - server: https://kubernetes.default.svc
      namespace: <namespace>
  clusterResourceWhitelist: []
";

const GIT_REPOSITORY: &str = "\
apiVersion: source.toolkit.fluxcd.io/v1
kind: GitRepository
metadata:
  name: <name>
  namespace: flux-system
spec:
  interval: 5m
  url: <repository>
  ref:
    branch: <branch>
";

const KUSTOMIZATION: &str = "\
apiVersion: kustomize.toolkit.fluxcd.io/v1
kind: Kustomization
metadata:
  name: <name>
  namespace: flux-system
spec:
  interval: 10m
  timeout: 5m
  path: <path>
  prune: true
  wait: true
  targetNamespace: <namespace>
  sourceRef:
    kind: GitRepository
    name: <name>
";

const HELM_REPOSITORY: &str = "\
apiVersion: source.toolkit.fluxcd.io/v1
kind: HelmRepository
metadata:
  name: <repository name>
  namespace: flux-system
spec:
  interval: 1h
  url: <chart repository>
";

const HELM_RELEASE: &str = "\
apiVersion: helm.toolkit.fluxcd.io/v2
kind: HelmRelease
metadata:
  name: <name>
  namespace: flux-system
spec:
  interval: 10m
  targetNamespace: <namespace>
  chart:
    spec:
      chart: <chart>
      version: <version>
      sourceRef:
        kind: HelmRepository
        name: <repository name>
  values: {}
";

const IMAGE_REPOSITORY: &str = "\
apiVersion: image.toolkit.fluxcd.io/v1
kind: ImageRepository
metadata:
  name: <name>
  namespace: flux-system
spec:
  image: <image>
  interval: 10m
";

const IMAGE_POLICY: &str = "\
apiVersion: image.toolkit.fluxcd.io/v1
kind: ImagePolicy
metadata:
  name: <name>
  namespace: flux-system
spec:
  imageRepositoryRef:
    name: <name>
  policy:
    semver:
      range: <range>
";

const NOTIFICATION_PROVIDER: &str = "\
apiVersion: notification.toolkit.fluxcd.io/v1beta3
kind: Provider
metadata:
  name: <provider>
  namespace: flux-system
spec:
  type: <type>
  secretRef:
    name: <existing Secret>
";

const ALERT: &str = "\
apiVersion: notification.toolkit.fluxcd.io/v1beta3
kind: Alert
metadata:
  name: <name>
  namespace: flux-system
spec:
  providerRef:
    name: <provider>
  eventSeverity: error
  eventSources:
    - kind: Kustomization
      name: '*'
";

pub fn list_gitops_definition_templates() -> Result<Vec<DefinitionTemplate>, AppError> {
    use DeliveryProvider::{Argo, Flux};
    let template = |id: &str, label: &str, provider, files: &[(&str, &str)]| DefinitionTemplate {
        id: id.into(),
        label: label.into(),
        provider,
        files: files
            .iter()
            .map(|(path, content)| PlanInputFile {
                path: (*path).into(),
                content: (*content).into(),
            })
            .collect(),
    };
    Ok(vec![
        template(
            "argo-application",
            "Application",
            Argo,
            &[("application.yaml", APPLICATION)],
        ),
        template(
            "argo-chart-application",
            "Application from a chart",
            Argo,
            &[("application.yaml", CHART_APPLICATION)],
        ),
        template(
            "argo-application-set",
            "ApplicationSet",
            Argo,
            &[("applicationset.yaml", APPLICATION_SET)],
        ),
        template(
            "argo-app-project",
            "AppProject",
            Argo,
            &[("appproject.yaml", APP_PROJECT)],
        ),
        template(
            "flux-git-kustomization",
            "Git source and Kustomization",
            Flux,
            &[
                ("gitrepository.yaml", GIT_REPOSITORY),
                ("kustomization.yaml", KUSTOMIZATION),
            ],
        ),
        template(
            "flux-helm-release",
            "Chart source and HelmRelease",
            Flux,
            &[
                ("helmrepository.yaml", HELM_REPOSITORY),
                ("helmrelease.yaml", HELM_RELEASE),
            ],
        ),
        template(
            "flux-image-policy",
            "Image policy",
            Flux,
            &[
                ("imagerepository.yaml", IMAGE_REPOSITORY),
                ("imagepolicy.yaml", IMAGE_POLICY),
            ],
        ),
        template(
            "flux-alert",
            "Alert",
            Flux,
            &[
                ("provider.yaml", NOTIFICATION_PROVIDER),
                ("alert.yaml", ALERT),
            ],
        ),
    ])
}
