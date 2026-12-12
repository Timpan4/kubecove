use super::*;
use serde_json::json;

#[test]
fn only_owned_revisions_are_sorted_and_only_images_cross_the_boundary() {
    let mut set = StatefulSet::default();
    set.metadata.name = Some("ledger".into());
    set.metadata.uid = Some("live".into());
    set.spec.selector.match_labels = Some([("app".into(), "ledger".into())].into());
    let owner = StatefulSetTarget::from_set(&set).unwrap();
    let revision = |number: i64, uid: &str, controller: bool| {
        serde_json::from_value::<ControllerRevision>(json!({
            "metadata": {
                "name": format!("ledger-{number}"),
                "ownerReferences": [{"apiVersion":"apps/v1","kind":"StatefulSet","name":"ledger","uid":uid,"controller":controller}]
            },
            "revision": number,
            "data": {"spec":{"template":{"spec":{"containers":[{
                "name":"main","image":"example/ledger:1","env":[{"name":"PRIVATE","value":"sensitive"}]
            }]}}}}
        })).unwrap()
    };
    let mut missing = revision(2, "live", true);
    missing.data.0 = json!({"unknown":"sensitive"});
    let rows = summarize(
        &owner,
        vec![
            missing,
            revision(10, "live", true),
            revision(99, "old", true),
            revision(100, "live", false),
        ],
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].revision.as_deref(), Some("10"));
    assert_eq!(rows[0].images.as_deref(), Some("main: example/ledger:1"));
    assert_eq!(rows[1].images, None);
    assert!(!serde_json::to_string(&rows).unwrap().contains("sensitive"));
    set.metadata.uid = None;
    assert!(StatefulSetTarget::from_set(&set).is_err());
}
