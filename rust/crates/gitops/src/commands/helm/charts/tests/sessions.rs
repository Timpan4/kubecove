use super::super::failure::Failure;
use super::*;
use crate::models::HelmChartIdentity;
use std::time::Duration;

fn details(digest: &str) -> HelmChartDetails {
    HelmChartDetails {
        digest: digest.into(),
        origin: "demo.tgz".into(),
        digest_verified: false,
        chart: HelmChartIdentity {
            name: "demo".into(),
            version: "1.0.0".into(),
            app_version: None,
        },
        description: None,
        kube_version: None,
        deprecated: false,
        default_values_yaml: String::new(),
        has_schema: false,
        dependencies: Vec::new(),
        crds: Vec::new(),
        uses_lookup: false,
    }
}

#[tokio::test]
async fn the_end_of_a_session_drops_everything_and_stops_a_download() {
    let sources = Sources::new(&[("charts.example.test", PUBLIC)], |_| Reply::Hang).await;
    let id = sources.approve("https://charts.example.test", true);
    let store = &sources.store;
    store.hold(vec![1], details("a")).unwrap();
    let source = Arc::downgrade(&store.source(&id).unwrap());
    let chart = Arc::downgrade(&store.held("a").unwrap());

    let search = search_helm_charts(
        HelmChartSearchRequest {
            source_id: id.clone(),
            query: String::new(),
        },
        State::new(store),
    );
    let close = async {
        while sources.seen().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        store.close();
    };
    let (searched, ()) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(search, close)
    })
    .await
    .expect("the download stops with the session");
    assert_eq!(searched.unwrap_err().kind, AppErrorKind::Session);

    assert!(source.upgrade().is_none(), "the credentials are gone");
    assert!(chart.upgrade().is_none() && store.held("a").is_none());
    assert_eq!(store.approved_origins(), [] as [std::string::String; 0]);
    assert!(
        store
            .approve(approval("https://charts.example.test", true))
            .is_err()
    );
    assert!(store.hold(vec![1], details("b")).is_err());
    assert!(store.held("b").is_none());
}

#[test]
fn the_least_recently_used_charts_make_room() {
    let store = HelmChartStore::default();
    for index in 0..8 {
        store
            .hold(vec![0; 10], details(&index.to_string()))
            .unwrap();
    }
    assert!(store.held("0").is_some());
    store.hold(vec![0; 10], details("8")).unwrap();
    assert!(store.held("0").is_some() && store.held("8").is_some());
    assert!(store.held("1").is_none());

    // 20 MiB each: only three fit in 64 MiB.
    for digest in ["x", "y", "z", "last"] {
        store
            .hold(vec![0; 20 * 1024 * 1024], details(digest))
            .unwrap();
    }
    assert!(store.held("x").is_none() && store.held("0").is_none());
    assert!(
        ["y", "z", "last"]
            .iter()
            .all(|digest| store.held(digest).is_some())
    );
}

#[test]
fn approving_the_same_address_again_replaces_its_credentials() {
    let store = HelmChartStore::default();
    let first = store
        .approve(approval("https://charts.example.test/a/index.yaml", true))
        .unwrap();
    assert_eq!(first.url, "https://charts.example.test/a");
    let again = store
        .approve(approval("https://CHARTS.example.test/a/", false))
        .unwrap();
    assert_eq!(again.id, first.id);
    assert!(!again.has_credentials);
    assert_eq!(store.sources().unwrap(), [again]);

    assert_eq!(
        store.remove(&first.id).unwrap(),
        [] as [kubecove_models::HelmChartSource; 0]
    );
    assert_eq!(
        store.source(&first.id).err().unwrap().kind,
        AppErrorKind::Validation
    );
}

#[tokio::test]
async fn addresses_that_hide_something_are_refused() {
    let store = HelmChartStore::default();
    for address in [
        "http://charts.example.test",
        "file:///srv/charts",
        "https://ci:pw@charts.example.test",
        "https://charts.example.test/?token=x",
        "https://charts.example.test/#x",
        "oci://ci:pw@registry.example.test/charts",
        "oci://registry.example.test/charts:1.0.0",
        "oci://registry.example.test/charts/%41",
        "oci://registry.example.test/Charts",
        "https://",
    ] {
        let error = store.approve(approval(address, false)).unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{address}");
        assert!(!error.message.contains("pw"), "{}", error.message);
    }
    for address in [
        "https://127.0.0.1/charts",
        "https://0x7f.1/charts",
        "https://[::ffff:10.0.0.1]/charts",
        "oci://192.168.1.4:5000/charts",
    ] {
        let refused = on_server(async { store.approve(approval(address, false)) }).await;
        assert_eq!(
            refused.unwrap_err().message,
            Failure::PrivateAddress.error("Charts").message,
            "{address}"
        );
        assert!(store.approve(approval(address, false)).is_ok(), "{address}");
    }
}

#[test]
fn a_cluster_credential_is_refused() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let store = HelmChartStore::default();
    let claims = URL_SAFE_NO_PAD.encode(r#"{"sub":"system:serviceaccount:apps:deployer"}"#);
    for password in [
        format!("header.{claims}.signature"),
        "k8s-aws-v1.aHR0cHM6Ly9zdHM".into(),
        "apiVersion: v1\nkind: Config\n".into(),
    ] {
        let mut request = approval("https://charts.example.test", true);
        request.password = Some(password.clone());
        let error = store.approve(request).unwrap_err();
        assert!(!error.message.contains(&password));
    }
    assert_eq!(
        store.sources().unwrap(),
        [] as [kubecove_models::HelmChartSource; 0]
    );
}

#[test]
fn docker_hub_is_asked_at_its_api_address() {
    let store = HelmChartStore::default();
    let hub = store
        .approve(approval("oci://docker.io/bitnamicharts", false))
        .unwrap();
    assert_eq!(hub.url, "oci://docker.io/bitnamicharts");
    assert!(
        store
            .approved_registry("https://registry-1.docker.io")
            .is_some()
    );
}
