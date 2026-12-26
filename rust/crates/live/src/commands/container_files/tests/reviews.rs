use super::super::review::{check_request, describe};
use super::fake::{DIRECTORY, FILE, FakeContainer, LINK, sha256};
use super::target;
use crate::models::{
    AppError, AppErrorKind, ContainerTransferDirection, ContainerTransferRequest,
    ContainerTransferReview, ContainerUploadSource, MAX_CONTAINER_TRANSFER_BYTES,
};
use k8s_openapi::api::core::v1::{HostPathVolumeSource, Pod};
use serde_json::json;

pub(super) fn pod() -> Pod {
    serde_json::from_value(json!({"metadata": {"name": "api"}, "spec": {
        "containers": [{"name": "app", "volumeMounts": [
            {"name": "credentials", "mountPath": "/etc/credentials"},
            {"name": "scratch", "mountPath": "/tmp"},
            {"name": "data", "mountPath": "/data"},
            {"name": "shared", "mountPath": "/shared", "readOnly": true},
            {"name": "token", "mountPath": "/var/run/secrets/kubernetes.io/serviceaccount"}
        ]}, {"name": "sidecar", "volumeMounts": [{"name": "tls", "mountPath": "/certs"}]}],
        "volumes": [
            {"name": "credentials", "secret": {"secretName": "db"}},
            {"name": "tls", "projected": {"sources": [{"secret": {"name": "tls"}}]}},
            {"name": "scratch", "emptyDir": {}},
            {"name": "data", "persistentVolumeClaim": {"claimName": "data"}},
            {"name": "shared", "persistentVolumeClaim": {"claimName": "shared"}},
            {"name": "token", "projected": {"sources": [{"serviceAccountToken": {"path": "token"}}]}}
        ]
    }}))
    .unwrap()
}

pub(super) fn container() -> FakeContainer {
    let fake = FakeContainer::new(&[
        (
            "/run/secrets/kubernetes.io/serviceaccount/token",
            FILE,
            b"t",
        ),
        ("/var/run", LINK, b"/run"),
        ("/var/log/app.log", FILE, b"l"),
        ("/app/link", LINK, b"log"),
        ("/app/pipe", 0o010_644, b""),
        ("/app/log", FILE, b"12345"),
        ("/etc/credentials/password", FILE, b"p"),
    ]);
    for directory in [
        "/app",
        "/etc",
        "/etc/credentials",
        "/tmp",
        "/data",
        "/shared",
    ] {
        fake.with(|state| {
            state
                .files
                .insert(directory.into(), (DIRECTORY, Vec::new()));
        });
    }
    fake
}

pub(super) async fn review(
    fake: &FakeContainer,
    path: &str,
    upload: Option<u64>,
) -> Result<ContainerTransferReview, AppError> {
    review_in(fake, &pod(), path, upload).await
}

async fn review_in(
    fake: &FakeContainer,
    pod: &Pod,
    path: &str,
    upload: Option<u64>,
) -> Result<ContainerTransferReview, AppError> {
    let request = ContainerTransferRequest {
        target: target(),
        direction: if upload.is_some() {
            ContainerTransferDirection::Upload
        } else {
            ContainerTransferDirection::Download
        },
        path: path.into(),
        source: upload.map(|size| ContainerUploadSource {
            file_name: "new.yaml".into(),
            size,
            sha256: sha256(b""),
        }),
        overwrite: false,
        kubeconfig_env_var: None,
    };
    describe(fake, pod, &request)
        .await
        .map(|(review, _)| review)
}

#[tokio::test]
async fn a_review_refuses_what_cannot_be_copied() {
    let fake = container();
    fake.with(|state| state.missing.insert("mv"));
    for (path, upload, kind, text) in [
        ("/", None, AppErrorKind::Validation, "root directory"),
        ("/app/link", None, AppErrorKind::Validation, "symbolic link"),
        (
            "/app/pipe",
            None,
            AppErrorKind::Validation,
            "device, socket or pipe",
        ),
        ("/app/none", None, AppErrorKind::NotFound, "was not found"),
        ("/app/../etc", None, AppErrorKind::Validation, "'..'"),
        (
            "/app/a",
            Some(MAX_CONTAINER_TRANSFER_BYTES + 1),
            AppErrorKind::Validation,
            "larger than the 512 MiB limit",
        ),
        (
            "/app/a",
            Some(0),
            AppErrorKind::UnsupportedOperation,
            "Container app has no mv. Use a debug container",
        ),
    ] {
        let error = review(&fake, path, upload).await.unwrap_err();
        assert_eq!(error.kind, kind, "{path}");
        assert!(error.message.contains(text), "{}", error.message);
    }
}

#[tokio::test]
async fn an_upload_review_says_how_long_the_file_lasts_and_refuses_read_only_volumes() {
    let fake = container();
    for (path, warning) in [
        ("/app/a", "The file is lost when container app restarts."),
        ("/tmp/a", "The file is on emptyDir volume scratch."),
        ("/data/a", "The file stays on volume data"),
    ] {
        let review = review(&fake, path, Some(0)).await.unwrap();
        assert!(
            review.warnings[0].starts_with(warning),
            "{:?}",
            review.warnings
        );
        assert!(review.existing.is_none());
    }
    for path in ["/etc/credentials/a", "/shared/a", "/app", "/none/a"] {
        assert!(review(&fake, path, Some(0)).await.is_err(), "{path}");
    }
    let existing = review(&fake, "/app/log", Some(0)).await.unwrap();
    assert_eq!(existing.existing.unwrap().size, Some(5));
    assert_eq!(fake.ran("tar"), 8, "only the probes ran");
}

#[tokio::test]
async fn an_upload_review_names_the_node_and_refuses_the_kernels_file_systems() {
    let fake = container();
    fake.with(|state| {
        for (path, mode, bytes) in [
            ("/proc/1/root/data/a", FILE, ""),
            ("/app/process", LINK, "/proc/1/root/data"),
            ("/app/node", LINK, "/srv/data"),
            ("/srv/data/a", FILE, ""),
            ("/sys/a", FILE, ""),
            ("/dev/shm/a", FILE, ""),
        ] {
            state
                .files
                .insert(path.into(), (mode, bytes.as_bytes().to_vec()));
        }
    });
    for (path, text) in [
        (
            "/proc/1/root/data/new",
            "Nothing can be uploaded to /proc/1/root/data. KubeCove writes no files below /proc.",
        ),
        (
            "/app/process/new",
            "Nothing can be uploaded to /app/process. KubeCove writes no files below /proc.",
        ),
        (
            "/sys/new",
            "Nothing can be uploaded to /sys. KubeCove writes no files below /sys.",
        ),
        (
            "/dev/shm/new",
            "Nothing can be uploaded to /dev/shm. KubeCove writes no files below /dev.",
        ),
    ] {
        let error = review(&fake, path, Some(0)).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{path}");
        assert_eq!(error.message, text);
    }

    // The runtime mounts the volume where the link leads.
    let mut pod = pod();
    let spec = pod.spec.as_mut().unwrap();
    spec.containers[0].volume_mounts.as_mut().unwrap()[2].mount_path = "/app/./node".into();
    let volume = &mut spec.volumes.as_mut().unwrap()[3];
    volume.persistent_volume_claim = None;
    volume.host_path = Some(HostPathVolumeSource {
        path: "/var/lib/data".into(),
        type_: None,
    });
    for path in ["/app/node/new", "/srv/data/new"] {
        let review = review_in(&fake, &pod, path, Some(0)).await.unwrap();
        assert_eq!(
            review.warnings,
            [
                "The file is written to the node, on hostPath volume data. It stays there when the Pod is gone, and the node and other Pods can use it."
            ]
        );
    }
}

#[test]
fn a_target_name_cannot_change_the_request_path() {
    assert!(check_request(&target()).is_ok());
    for change in [
        |target: &mut crate::models::ContainerFileTarget| target.pod_name = "../nodes".into(),
        |target: &mut crate::models::ContainerFileTarget| target.namespace = "a/b".into(),
        |target: &mut crate::models::ContainerFileTarget| target.pod_uid = String::new(),
    ] {
        let mut target = target();
        change(&mut target);
        assert!(check_request(&target).is_err());
    }
}
