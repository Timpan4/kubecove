use super::*;

impl Cluster {
    async fn export(
        self,
        purpose: FluxExportPurpose,
        version: Option<&str>,
    ) -> Result<FluxAdminExport, AppError> {
        let (client, _) = self.serve();
        let request = FluxAdminExportRequest {
            cluster_context: "dev".to_owned(),
            purpose,
            version: version.map(str::to_owned),
            kubeconfig_env_var: None,
        };
        let export = super::super::export(&client, &request).await?;
        let text = serde_json::to_string(&export).unwrap();
        assert!(!text.contains("s3cret"), "{text}");
        assert_eq!(
            export.notices[0],
            "KubeCove does not apply or push this change."
        );
        Ok(export)
    }

    /// What `flux bootstrap` leaves behind.
    fn bootstrapped(self, url: &str) -> Self {
        self.with(
            "GitRepository",
            "flux-system/flux-system",
            json!({
                "interval": "1m0s", "url": url, "ref": { "branch": "main" },
                "secretRef": { "name": "deploy-key" },
            }),
            json!({}),
        )
        .with(
            "Kustomization",
            "flux-system/flux-system",
            json!({
                "interval": "10m0s", "path": "./clusters/one", "prune": true,
                "sourceRef": { "kind": "GitRepository", "name": "flux-system" },
                "decryption": { "provider": "sops", "secretRef": { "name": "age" } },
                "postBuild": { "substitute": { "TOKEN": "s3cret" } },
            }),
            json!({}),
        )
    }
}

fn paths(export: &FluxAdminExport) -> Vec<&str> {
    export.files.iter().map(|file| file.path.as_str()).collect()
}

fn says(texts: &[String], part: &str) -> bool {
    texts.iter().any(|text| text.contains(part))
}

#[tokio::test]
async fn the_gate_comes_before_the_input_check() {
    let mut cluster = Cluster::new(FLUX).locked(&[]);
    cluster.allowed = &["deployments"];
    let error = cluster
        .export(FluxExportPurpose::Upgrade, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Forbidden);

    for (version, message) in [
        (None, "An upgrade needs the Flux version to move to."),
        (Some("latest"), "The Flux version must look like 2.8.1."),
        (
            Some("2.8.x"),
            "Without Flux Operator the Flux version must be exact, such as 2.8.1.",
        ),
    ] {
        let error = Cluster::new(FLUX)
            .locked(&[])
            .export(FluxExportPurpose::Upgrade, version)
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(error.message, message);
    }
}

#[tokio::test]
async fn an_upgrade_never_makes_up_the_release_manifest() {
    let export = Cluster::new(FLUX)
        .locked(&[])
        .bootstrapped("https://me:s3cret@git.example/fleet.git")
        .export(FluxExportPurpose::Upgrade, Some("v2.6.0"))
        .await
        .unwrap();
    assert_eq!(
        export.repository.as_deref(),
        Some("https://git.example/fleet.git")
    );
    assert_eq!(paths(&export), Vec::<&str>::new());
    assert!(says(
        &export.steps,
        "flux install --version=v2.6.0 --namespace=flux-system --components=kustomize-controller,helm-controller --export > clusters/one/flux-system/gotk-components.yaml"
    ));
    assert!(says(&export.notices, "gotk-components.yaml is missing"));
    assert!(says(&export.notices, "Flux 2.6.0 is older than 2.7.5"));
}

#[tokio::test]
async fn recovery_files_repeat_the_installation_and_name_its_secrets() {
    let export = Cluster::new(FLUX)
        .locked(&["--no-cross-namespace-refs=true"])
        .bootstrapped("ssh://git@git.example/fleet.git")
        .export(FluxExportPurpose::Recovery, None)
        .await
        .unwrap();
    assert_eq!(
        paths(&export),
        [
            "clusters/one/flux-system/kustomization.yaml",
            "clusters/one/flux-system/gotk-sync.yaml",
        ]
    );
    let file: Value = serde_yaml::from_str(&export.files[0].content).unwrap();
    assert_eq!(
        file["patches"][0]["target"]["name"],
        "(helm-controller|kustomize-controller)"
    );
    assert!(
        file["patches"][0]["patch"]
            .as_str()
            .unwrap()
            .contains("--no-cross-namespace-refs=true")
    );
    // Git over SSH needs its user, and a user name is no credential.
    assert!(
        export.files[1]
            .content
            .contains("url: ssh://git@git.example/fleet.git")
    );
    assert!(says(&export.steps, "--version=v2.7.5"));
    assert!(says(&export.steps, "Secret flux-system/deploy-key"));
    assert!(says(&export.steps, "Secret flux-system/age"));
    assert!(says(&export.notices, "spec.postBuild"));
}

#[tokio::test]
async fn an_empty_cluster_names_everything_that_is_missing() {
    let export = Cluster::new(&[])
        .export(FluxExportPurpose::Bootstrap, None)
        .await
        .unwrap();
    assert_eq!(export.repository, None);
    assert_eq!(paths(&export), ["flux-system/kustomization.yaml"]);
    assert!(says(&export.steps, "Choose the Flux version"));
    assert!(says(&export.steps, "Supply the address, branch and path"));
    assert!(says(&export.steps, "flux-system/gotk-sync.yaml"));

    let error = Cluster::new(&[])
        .export(FluxExportPurpose::Upgrade, Some("2.8.1"))
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn a_flux_instance_is_upgraded_in_its_own_manifest() {
    let export = Cluster::new(&[FLUX, FLUX_OPERATOR].concat())
        .locked(&[])
        .with(
            "FluxInstance",
            "flux-system/flux",
            json!({
                "distribution": { "version": "2.7.x", "registry": "ghcr.io/fluxcd" },
                "cluster": { "multitenant": true },
                "sync": {
                    "kind": "GitRepository", "url": "https://me:s3cret@git.example/fleet.git",
                    "path": "clusters/production", "pullSecret": "flux-system",
                },
                "kustomize": { "patches": [{ "patch": "value: s3cret" }] },
            }),
            json!({ "lastAppliedRevision": "v2.7.5@sha256:abc" }),
        )
        .export(FluxExportPurpose::Upgrade, Some("2.8.1"))
        .await
        .unwrap();
    assert_eq!(
        paths(&export),
        ["clusters/production/flux-system/flux-instance.yaml"]
    );
    let file: Value = serde_yaml::from_str(&export.files[0].content).unwrap();
    assert_eq!(file["spec"]["distribution"]["version"], "2.8.1");
    assert_eq!(file["spec"]["cluster"]["multitenant"], true);
    assert_eq!(file["spec"]["sync"]["url"], "https://git.example/fleet.git");
    // What the file leaves out is named, so that nobody replaces the current one without it.
    assert!(says(&export.notices, "spec.kustomize"));
    assert!(says(&export.notices, "spec.sync"));
    assert!(says(&export.notices, "which repository declares"));
    assert!(!says(&export.notices, "is older than"));
}
