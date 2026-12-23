//! Storage diagnosis steps, matching `web-storage.ts`.
use super::*;

const BODY: &str = "detail-body";

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectStorageClaim" => {
            let id = format!("storage-claim:{}", string(step, "claim"));
            reveal(window, BODY, &id, cx);
            assert_eq!(window.find(id).description(), Some(string(step, "binding")));
        }
        "expectStorageFinding" => {
            reveal(window, BODY, "storage-diagnosis", cx);
            let finding = window.within(BODY).find_by_label(string(step, "title"));
            let detail = finding.description().unwrap_or_default();
            assert!(detail.contains(string(step, "text")), "{detail}");
        }
        "expectNoStorageFinding" => {
            reveal(window, BODY, "storage-diagnosis", cx);
            assert!(window.try_find("storage-finding:0:0").is_none());
        }
        "expectStorageRow" => {
            let id = format!(
                "storage-row:0:{}:{}",
                string(step, "group"),
                string(step, "label")
            );
            reveal(window, BODY, &id, cx);
            assert_eq!(window.find(id).label(), Some(string(step, "value")));
        }
        "openStorageObject" => {
            reveal(window, BODY, "storage-diagnosis", cx);
            let label = format!("Open {}/{}", string(step, "kind"), string(step, "name"));
            let buttons = window.within(BODY).find_all_by_label(&label);
            let id = locate::id(buttons.first().expect("an Open button"));
            reveal(window, BODY, &id.to_string(), cx);
            window.click(id, cx);
        }
        "expectClusterStorageDetail" => {
            let identity = window.find("detail-identity");
            let expected = format!("{} Cluster {}", string(step, "kind"), string(step, "name"));
            assert_eq!(identity.label(), Some(expected.as_str()));
        }
        "refreshStorage" => {
            reveal(window, BODY, "storage-refresh", cx);
            window.click("storage-refresh", cx);
        }
        "expectStorageError" => {
            let text = string(step, "text");
            let shown = ["storage-error", "storage-open-error"]
                .into_iter()
                .find(|id| {
                    window
                        .try_find(*id)
                        .is_some_and(|line| line.label() == Some(text))
                })
                .unwrap_or_else(|| panic!("no storage error says {text}"));
            reveal(window, BODY, shown, cx);
        }
        "expectNoStorageDiagnosis" => {
            assert!(window.try_find("detail-identity").is_some());
            assert!(window.try_find("storage-diagnosis").is_none());
            assert!(window.try_find("storage-error").is_none());
            assert!(window.try_find("storage-open-error").is_none());
        }
        _ => return false,
    }
    true
}
