use super::*;
use crate::interaction::advance_ms;
use gpui_kit::AnyWindowHandle;

const FIRST_EVENT: &str = "BackOff Back-off restarting failed container app";

fn open_events(cx: &mut TestAppContext, backend: Arc<Controlled>) -> AnyWindowHandle {
    let handle = open(cx, backend);
    show_deployment_events(cx, handle);
    handle
}

fn show_deployment_events(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("resource:Deployment:payments:payments-api:mock-dev", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("show-events", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn event_sender(backend: &Controlled) -> mpsc::UnboundedSender<StreamMessage> {
    let streams = backend.live.streams.lock().unwrap();
    let (_, sender) = streams
        .iter()
        .find(|(target, tx)| {
            matches!(target, WatchTarget::Events(resource)
                if resource.cluster == "mock-dev"
                    && resource.kind == "Deployment"
                    && resource.namespace.as_deref() == Some("payments")
                    && resource.name == "payments-api")
                && !tx.is_closed()
        })
        .expect("selected resource has an Events watch");
    sender.clone()
}

fn notify_events(cx: &mut TestAppContext, backend: &Controlled, notices: usize) {
    let sender = event_sender(backend);
    let event = StreamMessage::ResourceEventsChanged {
        stream_id: "native".into(),
        target: WatchResourceTarget {
            cluster: "mock-dev".into(),
            kind: "Deployment".into(),
            namespace: Some("payments".into()),
            name: Some("payments-api".into()),
        },
        action: "applied".into(),
    };
    for _ in 0..notices {
        sender.send(event.clone()).unwrap();
    }
    cx.run_until_parked();
}

#[gpui_kit::test]
fn initial_event_read_errors_recover_on_the_web_tick(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.live.events_fail.store(true, Ordering::SeqCst);
    let handle = open_events(cx, backend.clone());
    assert_eq!(backend.live.events_reads.load(Ordering::SeqCst), 2);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("event:0").is_none());
        assert!(window.try_find("events-refresh-warning").is_none());
        assert_eq!(
            window.find("events-error").label(),
            Some("Failed to load events: Events unavailable (bearer [REDACTED])")
        );
    })
    .unwrap();
    backend.live.events_fail.store(false, Ordering::SeqCst);
    advance_ms(cx, 15_000);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
        assert!(window.try_find("events-error").is_none());
    })
    .unwrap();
}

// Failure mode: the read that recovers a failed one brings news of the object,
// and the delivery trace above it keeps the state from before.
#[gpui_kit::test]
fn the_first_events_after_a_failed_read_refresh_the_delivery_trace(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.live.events_fail.store(true, Ordering::SeqCst);
    let handle = open(cx, backend.clone());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("resource:Deployment:payments:payments-api:mock-dev", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let reads = || backend.live.delivery_reads.load(Ordering::SeqCst);
    let before = reads();
    backend.live.events_fail.store(false, Ordering::SeqCst);
    advance_ms(cx, 250);
    notify_events(cx, &backend, 1);
    assert_eq!(reads(), before + 1);
    advance_ms(cx, 250);
    notify_events(cx, &backend, 1);
    assert_eq!(reads(), before + 1, "the same events say nothing new");
}

#[gpui_kit::test]
fn successful_event_snapshot_survives_refresh_failure(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_events(cx, backend.clone());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
    })
    .unwrap();

    backend.live.events_fail.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        advance_ms(cx, 250);
        let before_refresh = backend.live.events_reads.load(Ordering::SeqCst);
        notify_events(cx, &backend, 1);
        assert_eq!(
            backend.live.events_reads.load(Ordering::SeqCst),
            before_refresh + 1
        );
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
            assert_eq!(
                window.find("events-refresh-warning").label(),
                Some("Events refresh failed: Events unavailable (bearer [REDACTED])")
            );
            assert!(window.try_find("events-watch-warning").is_none());
            assert!(window.try_find("events-error").is_none());
        })
        .unwrap();
    }

    backend.live.events_fail.store(false, Ordering::SeqCst);
    advance_ms(cx, 250);
    let before_replay = backend.live.events_reads.load(Ordering::SeqCst);
    notify_events(cx, &backend, 2);
    advance_ms(cx, 250);
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        before_replay + 1,
        "queued notices share one refresh"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
        assert!(window.try_find("events-refresh-warning").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn connected_catches_up_when_no_events_are_replayed(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_events(cx, backend.clone());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
    })
    .unwrap();

    advance_ms(cx, 250);
    let sender = event_sender(&backend);
    sender
        .send(StreamMessage::Status {
            stream_id: "native".into(),
            status: StreamStatus::Reconnecting,
            message: "Watch reconnecting".into(),
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("events-watch-warning").is_none());
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
    })
    .unwrap();
    backend.live.events_empty.store(true, Ordering::SeqCst);
    sender
        .send(StreamMessage::Status {
            stream_id: "native".into(),
            status: StreamStatus::Connected,
            message: "Watch connected".into(),
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("event:0").is_none());
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
    assert_eq!(backend.live.events_reads.load(Ordering::SeqCst), 3);
}

#[gpui_kit::test]
fn first_connection_catches_up_before_the_recovery_tick(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let (release, opening) = tokio::sync::oneshot::channel();
    *backend.live.events_open_gate.lock().unwrap() = Some(opening);
    let handle = open_events(cx, backend.clone());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
    })
    .unwrap();

    backend.live.events_empty.store(true, Ordering::SeqCst);
    release.send(()).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_refused_watch_start_still_refreshes_events(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.live.events_open_fails.store(true, Ordering::SeqCst);
    let handle = open_events(cx, backend.clone());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
        assert!(window.find("events-watch-warning").visible());
    })
    .unwrap();

    backend.live.events_empty.store(true, Ordering::SeqCst);
    advance_ms(cx, 15_000);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
        assert!(window.find("events-watch-warning").visible());
    })
    .unwrap();
    assert_eq!(backend.live.events_reads.load(Ordering::SeqCst), 2);
}

#[gpui_kit::test]
fn reconnect_can_complete_while_a_fallback_list_waits(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.live.events_open_fails.store(true, Ordering::SeqCst);
    let handle = open_events(cx, backend.clone());

    let (release, gate) = tokio::sync::oneshot::channel();
    *backend.live.events_gate.lock().unwrap() = Some(gate);
    backend.live.events_empty.store(true, Ordering::SeqCst);
    backend
        .live
        .events_open_fails
        .store(false, Ordering::SeqCst);
    advance_ms(cx, 15_000);

    assert!(!event_sender(&backend).is_closed());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("events-watch-warning").is_none());
    })
    .unwrap();
    release.send(()).unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pending_watch_start_still_refreshes_events(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open(cx, backend.clone());
    let (release, opening) = tokio::sync::oneshot::channel();
    *backend.live.events_open_gate.lock().unwrap() = Some(opening);
    show_deployment_events(cx, handle);
    assert!(backend.live.events_open_gate.lock().unwrap().is_none());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("event:0").label(), Some(FIRST_EVENT));
    })
    .unwrap();

    backend.live.events_empty.store(true, Ordering::SeqCst);
    advance_ms(cx, 15_000);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
    release.send(()).unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn stopped_watch_refreshes_events_before_replacement_connects(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_events(cx, backend.clone());
    let sender = event_sender(&backend);
    sender
        .send(StreamMessage::Stopped {
            stream_id: "native".into(),
        })
        .unwrap();
    cx.run_until_parked();
    assert!(sender.is_closed());
    let (release, opening) = tokio::sync::oneshot::channel();
    *backend.live.events_open_gate.lock().unwrap() = Some(opening);
    backend.live.events_empty.store(true, Ordering::SeqCst);

    advance_ms(cx, 15_000);
    assert!(backend.live.events_open_gate.lock().unwrap().is_none());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
    release.send(()).unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn stopped_watch_reconnects_while_its_list_read_waits(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_events(cx, backend.clone());
    advance_ms(cx, 250);
    let (release, gate) = tokio::sync::oneshot::channel();
    *backend.live.events_gate.lock().unwrap() = Some(gate);
    notify_events(cx, &backend, 1);
    assert!(backend.live.events_gate.lock().unwrap().is_none());
    let reads_before_stop = backend.live.events_reads.load(Ordering::SeqCst);
    let stopped = event_sender(&backend);
    stopped
        .send(StreamMessage::Stopped {
            stream_id: "native".into(),
        })
        .unwrap();
    cx.run_until_parked();
    advance_ms(cx, 15_000);
    assert!(stopped.is_closed());
    assert!(!event_sender(&backend).is_closed());
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        reads_before_stop
    );

    backend.live.events_empty.store(true, Ordering::SeqCst);
    release.send(()).unwrap();
    cx.run_until_parked();
    advance_ms(cx, 250);
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        reads_before_stop + 1
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn notice_during_a_pending_event_refresh_triggers_another_read(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    open_events(cx, backend.clone());
    advance_ms(cx, 250);
    let before_refresh = backend.live.events_reads.load(Ordering::SeqCst);
    let (release, gate) = tokio::sync::oneshot::channel();
    *backend.live.events_gate.lock().unwrap() = Some(gate);
    notify_events(cx, &backend, 1);
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        before_refresh + 1
    );
    notify_events(cx, &backend, 1);
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        before_refresh + 1
    );

    release.send(()).unwrap();
    cx.run_until_parked();
    advance_ms(cx, 250);
    assert_eq!(
        backend.live.events_reads.load(Ordering::SeqCst),
        before_refresh + 2
    );
}

#[gpui_kit::test]
fn an_initial_read_and_catch_up_do_not_overlap(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let (release, gate) = tokio::sync::oneshot::channel();
    *backend.live.events_gate.lock().unwrap() = Some(gate);
    let handle = open_events(cx, backend.clone());
    backend.live.events_empty.store(true, Ordering::SeqCst);
    notify_events(cx, &backend, 2);
    assert_eq!(backend.live.events_reads.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(backend.live.events_reads.load(Ordering::SeqCst), 2);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("empty:No events").visible());
        assert!(window.try_find("event:0").is_none());
    })
    .unwrap();
}
