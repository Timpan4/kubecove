//! Failure mode: a Flux path is read for the object that replaced the opened one, so the
//! backend cannot say that the opened object is gone.
use super::*;
use kubecove_lib::models::{FluxAutomationTarget, FluxAutomationTrace};

#[derive(Default)]
pub(super) struct FluxControls {
    /// The UID of the listed policy. The details read always returns `live-uid`.
    listed: Mutex<Option<Option<&'static str>>>,
    traced: Mutex<Vec<Option<String>>>,
}

impl FluxControls {
    pub(super) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        let uid = (*self.listed.lock().unwrap())?;
        Some(vec![
            serde_json::from_value(json!({
                "kind": "ImagePolicy", "apiVersion": "image.toolkit.fluxcd.io/v1", "cluster": context,
                "name": "web", "namespace": "payments", "age": "1d", "dynamic": true, "uid": uid,
            }))
            .unwrap(),
        ])
    }

    pub(super) fn live(&self, summary: ResourceSummary) -> ResourceSummary {
        if self.listed.lock().unwrap().is_none() {
            return summary;
        }
        ResourceSummary::from(ResourceFields {
            uid: Some("live-uid".into()),
            ..summary.into_fields()
        })
    }

    pub(super) fn trace(&self, target: FluxAutomationTarget) -> Read<FluxAutomationTrace> {
        self.traced.lock().unwrap().push(target.uid);
        Box::pin(async { Err(AppError::new("No trace", AppErrorKind::Network)) })
    }
}

#[gpui_kit::test]
fn a_flux_path_is_read_for_the_opened_object(cx: &mut TestAppContext) {
    for (listed, traced) in [(Some("opened-uid"), "opened-uid"), (None, "live-uid")] {
        let backend = Arc::new(Controlled::default());
        *backend.flux.listed.lock().unwrap() = Some(listed);
        let handle = open(cx, backend.clone());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("resource:ImagePolicy:payments:web:mock-dev", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            *backend.flux.traced.lock().unwrap(),
            [Some(traced.to_owned())]
        );
    }
}
