use super::fake::{DIRECTORY, FILE, FakeContainer, LINK};
use super::reviews::{container, pod, review};
use super::{kind, message, save};
use crate::models::{
    AppError, AppErrorKind, ContainerTransferFailureKind as Kind, ContainerTransferState,
};
use k8s_openapi::api::core::v1::{HostPathVolumeSource, Pod};
use std::fs;

async fn refusal(fake: &FakeContainer, pod: &Pod, path: &str) -> Option<AppError> {
    let request = crate::models::ContainerTransferRequest {
        target: super::target(),
        direction: crate::models::ContainerTransferDirection::Download,
        path: path.into(),
        source: None,
        overwrite: false,
        kubeconfig_env_var: None,
    };
    super::super::review::describe(fake, pod, &request)
        .await
        .err()
}

fn with_links() -> FakeContainer {
    let fake = container();
    for (path, mode, bytes) in [
        ("/app/creds", LINK, "/etc/credentials"),
        ("/app/up", LINK, "../etc"),
        ("/app/twice", LINK, "up"),
        ("/app/odd", LINK, "log/../../etc"),
        ("/app/loop", LINK, "loop"),
        ("/app/process", LINK, "/proc/1"),
        ("/etc/hosts", FILE, "h"),
        ("/etc/conf.d/a", FILE, "a"),
        ("/proc/1/environ", FILE, "PASSWORD=x"),
        ("/proc/1/root/etc/hosts", FILE, "h"),
        // Its runtime mounted /certs through this link, below the root of process 1.
        ("/proc/1/root/certs", LINK, "/srv/certs"),
        ("/proc/1/root/srv/certs/tls.key", FILE, "k"),
        ("/proc/1/root/srv/keys", LINK, "certs"),
        ("/proc/1/root/opt/app", FILE, "a"),
        ("/proc/1/root/srv/out", LINK, "../../../x"),
        ("/proc/x/a", FILE, "a"),
        // It starts at the root of this container, not of process 1.
        ("/proc/1/root/srv/own", LINK, "/etc/credentials"),
        ("/proc/1/root/proc/1/environ", FILE, "PASSWORD=x"),
        ("/sys/kernel/notes", FILE, "n"),
        ("/dev/shm/a", FILE, "a"),
    ] {
        fake.with(|state| {
            state
                .files
                .insert(path.into(), (mode, bytes.as_bytes().to_vec()));
        });
    }
    fake
}

#[tokio::test]
async fn a_review_refuses_every_way_to_a_secret_value() {
    let fake = with_links();
    for (path, text) in [
        (
            "/etc/credentials/password",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
        (
            "/etc/credentials",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
        (
            "/app/creds/password",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
        (
            "/app/up/credentials/password",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
        (
            "/app/twice/credentials/password",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
        (
            "/run/secrets/kubernetes.io/serviceaccount/token",
            "is on projected Secret or token volume token (/var/run/secrets/kubernetes.io/serviceaccount).",
        ),
        (
            "/var/run/secrets/kubernetes.io/serviceaccount/token",
            "is on projected Secret or token volume token (/var/run/secrets/kubernetes.io/serviceaccount).",
        ),
        (
            "/etc",
            "contains Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container. Download a narrower directory instead.",
        ),
        ("/run", "contains projected Secret or token volume token"),
        (
            "/proc/1/environ",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        (
            "/proc/self/environ",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        (
            "/proc/self/root/etc/hosts",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        (
            "/proc/1/root",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        (
            "/proc/1/root/proc/1/environ",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        (
            "/app/process/environ",
            "is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.",
        ),
        ("/sys/kernel/notes", "is below /sys or /dev"),
        ("/dev/shm/a", "is below /sys or /dev"),
        // Mounted by the other container only.
        (
            "/proc/1/root/srv/certs/tls.key",
            "is on projected Secret or token volume tls (/certs).",
        ),
        (
            "/proc/1/root/srv/keys/tls.key",
            "is on projected Secret or token volume tls (/certs).",
        ),
        ("/proc/1/root/etc", "contains Secret volume credentials"),
        (
            "/proc/1/root/srv/own/password",
            "is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container.",
        ),
    ] {
        let error = review(&fake, path, None).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{path}");
        assert!(error.message.starts_with(path), "{}", error.message);
        assert!(error.message.contains(text), "{}", error.message);
    }
    assert_eq!(fake.ran("cat"), 0);
}

#[tokio::test]
async fn a_path_that_cannot_be_resolved_is_refused_and_an_ordinary_one_is_not() {
    let fake = with_links();
    // The last path is `/var`, whose `run` is a link that an archive does not follow.
    for path in [
        "/app/log",
        "/etc/hosts",
        "/etc/conf.d",
        "/app/up/hosts",
        "/proc/1/root/etc/hosts",
        "/proc/1/root/opt",
        "/var",
    ] {
        let review = review(&fake, path, None).await.unwrap();
        assert!(review.warnings.is_empty(), "{path}");
    }
    for path in ["/app/odd/hosts", "/proc/1/root/srv/out/a", "/app/loop/a"] {
        assert!(review(&fake, path, None).await.is_err(), "{path}");
    }
    // Also without any Secret mount, because it holds /proc.
    let root = refusal(&fake, &Pod::default(), "/").await;
    assert_eq!(
        root.unwrap().message,
        "The root directory cannot be copied. Pick a directory in it."
    );
    fake.with(|state| state.missing.insert("readlink"));
    // The second path has no link, but the token's mount path has one.
    for path in ["/app/up/hosts", "/app/log"] {
        let error = review(&fake, path, None).await.unwrap_err();
        assert_eq!(
            error.message,
            format!("Container app could not say where {path} leads, so it is not copied.")
        );
    }
}

#[tokio::test]
async fn a_review_refuses_the_files_of_the_node() {
    const NODE: &str = "KubeCove does not copy the node's files, which can hold Secret values.";
    const SECRET: &str = "KubeCove does not copy Secret values out of a container.";
    const NARROWER: &str = "Download a narrower directory instead.";

    let mut pod: Pod = serde_json::from_value(serde_json::json!({"spec": {
        "containers": [{"name": "app", "volumeMounts": [
            {"name": "host", "mountPath": "/host", "readOnly": true},
            {"name": "logs", "mountPath": "/mnt/node/logs"},
            {"name": "logs", "mountPath": "/opt/both/logs"},
            {"name": "credentials", "mountPath": "/opt/both/credentials"}
        ]}, {"name": "agent", "volumeMounts": [{"name": "host", "mountPath": "/node"}]}],
        "volumes": [
            {"name": "host", "hostPath": {"path": "/"}},
            {"name": "logs", "hostPath": {"path": "/var/log"}},
            {"name": "credentials", "secret": {"secretName": "db"}}
        ]
    }}))
    .unwrap();
    let fake = FakeContainer::new(&[
        ("/app/log", FILE, b"l"),
        ("/app/node", LINK, b"/host/var"),
        ("/app/parent", LINK, b"../mnt"),
        ("/host/var/lib/kubelet/token", FILE, b"t"),
        ("/mnt/node/logs/kubelet.log", FILE, b"l"),
        ("/mnt/other/a", FILE, b"a"),
        ("/node/a", FILE, b"a"),
        ("/opt/both/logs/a", FILE, b"a"),
        ("/opt/both/credentials/password", FILE, b"p"),
        ("/proc/1/root/node/a", FILE, b"a"),
        ("/proc/1/root/srv/a", FILE, b"a"),
        ("/app/process", LINK, b"/proc/1/root/srv"),
    ]);
    for (path, text) in [
        (
            "/host",
            format!("is on hostPath volume host (/host). {NODE}"),
        ),
        (
            "/host/var/lib/kubelet/token",
            format!("is on hostPath volume host (/host). {NODE}"),
        ),
        (
            "/app/node/lib/kubelet/token",
            format!("is on hostPath volume host (/host). {NODE}"),
        ),
        (
            "/mnt",
            format!("contains hostPath volume logs (/mnt/node/logs). {NODE} {NARROWER}"),
        ),
        (
            "/app/parent/node",
            format!("contains hostPath volume logs (/mnt/node/logs). {NODE} {NARROWER}"),
        ),
        // Mounted by the other container only.
        (
            "/proc/1/root/node/a",
            format!("is on hostPath volume host (/node). {NODE}"),
        ),
        (
            "/opt",
            format!(
                "contains Secret volume credentials (/opt/both/credentials), hostPath volume logs (/opt/both/logs). {SECRET} {NODE} {NARROWER}"
            ),
        ),
    ] {
        let error = refusal(&fake, &pod, path).await.expect(path);
        assert_eq!(error.kind, AppErrorKind::Validation, "{path}");
        assert_eq!(error.message, format!("{path} {text}"));
    }
    // The last two are in another process, which is on the node only with `hostPID`.
    for (path, on_node) in [
        ("/app/log", false),
        ("/mnt/other", false),
        ("/node/a", false),
        ("/proc/1/root/srv/a", true),
        ("/app/process/a", true),
    ] {
        pod.spec.as_mut().unwrap().host_pid = None;
        assert!(refusal(&fake, &pod, path).await.is_none(), "{path}");
        pod.spec.as_mut().unwrap().host_pid = Some(true);
        let error = refusal(&fake, &pod, path).await;
        assert_eq!(
            error.map(|error| error.message),
            on_node.then(|| format!(
                "{path} can be on the node, because the Pod uses hostPID. {NODE}"
            ))
        );
    }
}

/// The Pod with its first mount, the Secret, at another path.
fn mounted_at(path: &str) -> Pod {
    let mut pod = pod();
    let spec = pod.spec.as_mut().unwrap();
    spec.containers[0].volume_mounts.as_mut().unwrap()[0].mount_path = path.into();
    pod
}

#[tokio::test]
async fn a_mount_path_is_compared_the_way_the_runtime_reads_it() {
    let fake = with_links();
    for written in [
        "/etc/./credentials",
        "/etc//credentials/",
        "/app/../etc/credentials",
        "/none/../../etc/credentials",
        "./etc/credentials",
        "etc/credentials",
    ] {
        let pod = mounted_at(written);
        let below = refusal(&fake, &pod, "/etc/credentials/password").await;
        let message = below.expect(written).message;
        assert!(message.contains("is on Secret volume credentials"));
        let above = refusal(&fake, &pod, "/etc").await.expect(written).message;
        assert!(above.contains("contains Secret volume credentials"));
        assert!(refusal(&fake, &pod, "/app/log").await.is_none());
    }
    // `/app/up` is a link, so this is `/credentials` or `/app/credentials`.
    let error = refusal(&fake, &mounted_at("/app/up/../credentials"), "/app/log").await;
    assert_eq!(
        error.unwrap().message,
        "Container app could not say where /app/log leads, so it is not copied."
    );
}

#[tokio::test]
async fn a_mount_path_that_cannot_be_read_refuses_the_copy() {
    let fake = container();
    fake.with(|state| {
        for (path, mode, bytes) in [
            ("/root/creds", LINK, "/srv/creds"),
            ("/srv/creds/password", FILE, "p"),
        ] {
            state
                .files
                .insert(path.into(), (mode, bytes.as_bytes().to_vec()));
        }
    });
    let pod = mounted_at("/root/creds");
    let path = "/srv/creds/password";
    let known = refusal(&fake, &pod, path).await.unwrap();
    assert!(known.message.contains("is on Secret volume credentials"));
    fake.with(|state| state.denied = Some("/root/"));
    assert_eq!(
        refusal(&fake, &pod, path).await.unwrap().message,
        "Container app could not say where /srv/creds/password leads, so it is not copied."
    );
}

#[tokio::test]
async fn a_certificate_key_is_refused_and_a_mount_below_sys_or_dev_blocks_nothing_else() {
    let pod: Pod = serde_json::from_value(serde_json::json!({"spec": {
        "containers": [{"name": "app", "volumeMounts": [
            {"name": "tls", "mountPath": "/etc/tls"},
            {"name": "cgroup", "mountPath": "/sys/fs/cgroup"},
            {"name": "memory", "mountPath": "/dev/shm"},
            {"name": "sysctl", "mountPath": "/proc/sys/net"}
        ]}],
        "volumes": [
            {"name": "tls", "projected": {"sources": [{"podCertificate": {
                "signerName": "example.com/signer", "keyType": "ED25519", "credentialBundlePath": "tls.pem"
            }}]}},
            {"name": "cgroup", "hostPath": {"path": "/sys/fs/cgroup"}},
            {"name": "memory", "hostPath": {"path": "/dev/shm"}},
            {"name": "sysctl", "hostPath": {"path": "/proc/sys/net"}}
        ]
    }}))
    .unwrap();
    let fake = with_links();
    fake.with(|state| {
        let key = (FILE, b"k".to_vec());
        state.files.insert("/etc/tls/tls.pem".into(), key);
    });
    assert_eq!(
        refusal(&fake, &pod, "/etc/tls/tls.pem")
            .await
            .unwrap()
            .message,
        "/etc/tls/tls.pem is on projected certificate key volume tls (/etc/tls). KubeCove does not copy Secret values out of a container."
    );
    for path in ["/app/log", "/proc/1/root/etc/hosts"] {
        assert!(refusal(&fake, &pod, path).await.is_none(), "{path}");
    }
    let shared = refusal(&fake, &pod, "/dev/shm/a").await.unwrap();
    assert!(shared.message.contains("is below /sys or /dev"));
}

#[tokio::test]
async fn a_copy_checks_links_and_mounts_again() {
    let local = super::directory();
    let fake = FakeContainer::new(&[
        ("/app/data", DIRECTORY, b""),
        ("/app/data/password", FILE, b"p"),
        ("/etc/credentials/password", FILE, b"p"),
    ]);
    let reviewed = review(&fake, "/app/data/password", None).await.unwrap();

    // The parent becomes a link to the mount.
    fake.with(|state| {
        state.pod = pod();
        state.files.remove("/app/data/password");
        state
            .files
            .insert("/app/data".into(), (LINK, b"/etc/credentials".to_vec()));
    });
    let linked = save(&fake, &reviewed, local.join("a")).await;
    assert_eq!(kind(&linked), Some(Kind::FileChanged));
    assert_eq!(
        message(&linked),
        "Nothing was copied. /app/data/password is on Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container."
    );

    // A mount appears where the file is.
    fake.with(|state| {
        state
            .files
            .insert("/app/data".into(), (DIRECTORY, Vec::new()));
        state
            .files
            .insert("/app/data/password".into(), (FILE, b"p".to_vec()));
        let spec = state.pod.spec.as_mut().unwrap();
        let mounts = spec.containers[0].volume_mounts.as_mut().unwrap();
        mounts[0].mount_path = "/app/data".into();
    });
    let mounted = save(&fake, &reviewed, local.join("a")).await;
    assert_eq!(mounted.state, ContainerTransferState::Failed);
    assert!(message(&mounted).contains("is on Secret volume credentials (/app/data)."));

    // The same mount now shows the node's files.
    fake.with(|state| {
        let volumes = state.pod.spec.as_mut().unwrap().volumes.as_mut().unwrap();
        volumes[0].secret = None;
        volumes[0].host_path = Some(HostPathVolumeSource {
            path: "/var/lib".into(),
            type_: None,
        });
    });
    let node = save(&fake, &reviewed, local.join("a")).await;
    assert_eq!(kind(&node), Some(Kind::FileChanged));
    assert!(message(&node).contains("is on hostPath volume credentials (/app/data)."));
    assert_eq!(fake.ran("cat"), 0);
    assert_eq!(fs::read_dir(&local).unwrap().count(), 0);
    fs::remove_dir_all(local).unwrap();
}
