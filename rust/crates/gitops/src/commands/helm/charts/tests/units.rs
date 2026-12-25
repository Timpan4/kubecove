use super::super::address::is_public;
use super::super::failure::Failure;
use super::super::index::Index;
use super::super::version::Version;
use super::*;

#[test]
fn only_internet_addresses_are_public() {
    for address in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "168.63.129.16",
        "169.254.169.254",
        "172.31.255.255",
        "192.168.0.1",
        "198.19.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::127.0.0.1",
        "::ffff:127.0.0.1",
        "::ffff:0:10.0.0.1",
        "64:ff9b::a00:1",
        "64:ff9b:1::1",
        "2001::1",
        "2001:db8::1",
        "2002:a00:1::1",
        "fc00::1",
        "fe80::1",
        "fec0::1",
        "ff02::1",
    ] {
        assert!(!is_public(address.parse().unwrap()), "{address}");
    }
    for address in [
        "93.184.215.14",
        "100.128.0.1",
        "172.32.0.1",
        "192.0.1.1",
        "::ffff:93.184.215.14",
        "64:ff9b::5db8:d70e",
        "2606:4700::1111",
        "2001:4860:4860::8888",
    ] {
        assert!(is_public(address.parse().unwrap()), "{address}");
    }
}

#[test]
fn versions_sort_by_precedence() {
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "v1.0.0",
        "1.2",
        "1.10.0",
    ];
    let mut versions: Vec<&str> = ordered.iter().rev().copied().collect();
    versions.sort_by_key(|version| Version::parse(version).unwrap());
    assert_eq!(versions, ordered);
    for other in ["", "latest", "1.0.0.0", "1.x", "1.0.0-", "sha256-ab.sig"] {
        assert!(Version::parse(other).is_none(), "{other}");
    }
}

#[test]
fn an_index_is_searched_by_name_and_description() {
    let index = Index::parse(
        b"entries:
  web:
  - {version: 1.9.0, appVersion: 1.27, description: Serves pages}
  - {version: 2.0.0-rc.1}
  - {version: 1.10.0, description: \"Serves\\npages\", deprecated: true}
  - {appVersion: no version}
  database:
  - {version: 0.1.0-alpha}
  empty: []
  none:
",
    )
    .ok()
    .unwrap();
    let all = index.search(" ");
    let names: Vec<&str> = all.charts.iter().map(|chart| chart.name.as_str()).collect();
    assert_eq!((names, all.total), (vec!["database", "web"], 2));

    let found = index.search("PAGES");
    let [web] = found.charts.as_slice() else {
        panic!("one chart: {found:?}");
    };
    assert_eq!(web.latest_version, "1.10.0");
    assert_eq!(web.description.as_deref(), Some("Serves pages"));
    assert!(web.deprecated);

    let versions = index.versions("web").unwrap();
    assert_eq!(versions[0].version, "2.0.0-rc.1");
    assert_eq!(versions[2].app_version.as_deref(), Some("1.27"));
    assert!(index.versions("other").is_none());
}

#[test]
fn an_index_that_is_small_but_has_too_many_nodes_is_refused() {
    let mut bomb = b"entries: [".to_vec();
    bomb.extend(b"a,".repeat(2_000_001));
    assert!(matches!(
        failure_of(Index::parse(&bomb)),
        Failure::TooLarge(_)
    ));
    for other in ["<html></html>", "apiVersion: v1", "entries: 3"] {
        assert!(matches!(
            failure_of(Index::parse(other.as_bytes())),
            Failure::Unreadable(_)
        ));
    }
}
