use super::*;
use serde_json::json;

fn map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => panic!("expected an object"),
    }
}

fn secret(name: &str, value: &str) -> Value {
    json!({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": name},
        "data": {"value": STANDARD.encode(value)}})
}

#[test]
fn a_value_that_ends_up_in_a_secret_is_hidden_under_a_harmless_key() {
    let before = map(json!({"greeting": "correct-horse", "replicaCount": 2, "pin": 4711}));
    let after = map(json!({"greeting": "battery-staple", "replicaCount": 3, "pin": 4711}));
    let objects = [secret("old", "correct-horse"), secret("pin", "4711")];
    let sensitive = Sensitive::collect([&before, &after], &objects);

    let changes = sensitive.changes(&before, &after);

    // The new value is in no Secret yet, and it still must not show beside the old one.
    let greeting = &changes[0];
    assert_eq!(greeting.path, "greeting");
    assert!(greeting.redacted && greeting.before.is_none() && greeting.after.is_none());
    assert_eq!(changes[1].before.as_deref(), Some("2"));
    assert_eq!(changes[1].after.as_deref(), Some("3"));
    assert_eq!(changes.len(), 2);
    let listed = sensitive.list(&before);
    assert!(
        listed
            .iter()
            .any(|value| value.path == "pin" && value.redacted)
    );
}

#[test]
fn credential_keys_are_hidden_and_references_to_secrets_are_not() {
    let config = map(json!({
        "auth": {"adminPassword": "x1", "existingSecret": "grafana-auth", "secretName": "tls"},
        "extraEnv": [{"name": "URL", "value": "https://user:pw@db.example.test"}],
        "podAnnotations": {"example.test/team": "core"},
        "secrets": {"create": true}
    }));

    let listed = Sensitive::default().list(&config);

    let hidden: Vec<_> = listed
        .iter()
        .filter(|value| value.redacted)
        .map(|value| value.path.as_str())
        .collect();
    assert_eq!(hidden, ["auth.adminPassword", "extraEnv[0].value"]);
    assert!(
        listed
            .iter()
            .any(|value| value.path == "podAnnotations.example\\.test/team")
    );
}

#[test]
fn engine_messages_lose_every_sensitive_value() {
    let config = map(json!({"auth": {"password": "hunter22", "token": "ab"}}));
    let sensitive = Sensitive::collect([&config], []);

    let text = sensitive.text("at '/x': 'hunter22-suffix' is not 'ab', see table");

    assert!(!text.contains("hunter22"));
    assert!(!text.contains("'ab'"));
    // Two letters are everywhere, so only the quoted value goes.
    assert!(text.contains("table"));
}

#[test]
fn a_value_is_hidden_when_a_message_escapes_or_cuts_it() {
    let config = map(json!({"auth": {"password": "pa'ss\"wo\\rd<é\n1", "token": "a'b"}}));
    let sensitive = Sensitive::collect([&config], []);

    for written in [
        // The schema library, Go's %q, JSON, and JSON inside JSON.
        r#"at '/x': 'pa\'ss"wo\\rd<é\n1' is refused"#,
        r#"unknown "pa'ss\"wo\\rd<é\n1""#,
        r#"{"x":"pa'ss\"wo\\rd\u003cé\n1"}"#,
        r#"{\"x\":\"pa'ss\\\"wo\\\\rd\\u003c\\u00e9\\n1\"}"#,
    ] {
        let shown = sensitive.text(written);
        assert!(shown.contains("[REDACTED]"), "{shown}");
        assert!(!shown.contains("wo") && !shown.contains("rd"), "{shown}");
    }
    assert!(!sensitive.text(r"'a\'b' is refused").contains("a\\'b"));

    let config = map(json!({"auth": {"password": "hunter22-and-more"}}));
    let shown = Sensitive::collect([&config], []).text("cannot unmarshal !!str `hunter2...`");
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[test]
fn objects_keep_no_secret_data_and_no_copy_of_it() {
    let stored = secret("auth", "correct-horse");
    let deployment = json!({"kind": "Deployment", "spec": {
        "args": ["--dsn=postgres://app:correct-horse@db"],
        "env": [{"name": "API_TOKEN", "value": "plain"}, {"name": "MODE", "value": "fast"}],
        "replicas": 2
    }});
    let sensitive = Sensitive::collect([], [&stored]);

    let shown = sensitive.object(&stored).to_string();
    assert!(!shown.contains(&STANDARD.encode("correct-horse")));
    let shown = sensitive.object(&deployment);
    assert!(!shown.to_string().contains("correct-horse"));
    assert_ne!(shown["spec"]["env"][0]["value"], "plain");
    assert_eq!(shown["spec"]["env"][1]["value"], "fast");
    assert_eq!(shown["spec"]["replicas"], 2);
}
