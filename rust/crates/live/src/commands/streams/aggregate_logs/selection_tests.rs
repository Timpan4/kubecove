//! What an aggregate stream reads and what it says about the rest, against a fake API server.
use super::{super::owner::PodOwner, *};
use crate::models::{LogPodSelection, LogSourceState};
use bytes::Bytes;
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};
use std::{
    collections::HashMap as Map,
    convert::Infallible,
    sync::{Arc, Mutex},
};

/// How the server answers one Pod's log GET.
#[derive(Clone)]
enum Log {
    /// Sends the line and stays open.
    Open(&'static str),
    /// Sends the line and ends.
    Ended(&'static str),
    Refused(u16, &'static str),
}

#[derive(Default)]
struct World {
    pods: Vec<Pod>,
    logs: Map<String, Log>,
    /// The Pods behind the names by the time a source checks its own, when not `pods`.
    taken_over: Vec<Pod>,
    replica_sets: Map<String, (u16, serde_json::Value)>,
    /// `pod?query` of every log GET.
    requests: Vec<String>,
    received: Vec<StreamMessage>,
}

type Shared = Arc<Mutex<World>>;

fn pod_uid(name: &str, uid: &str, containers: &[&str]) -> Pod {
    let mut pod = pod(name, containers);
    pod.metadata.uid = Some(uid.into());
    pod
}

fn respond(status: u16, body: &serde_json::Value) -> Response<MockBody> {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::from(body.to_string())).boxed_unsync())
        .unwrap()
}

fn failure(code: u16, message: &str) -> serde_json::Value {
    json!({"apiVersion": "v1", "kind": "Status", "status": "Failure", "code": code, "message": message})
}

fn answer(
    world: &Shared,
    request: &Request<Body>,
    watch: &mut Option<mpsc::UnboundedReceiver<Bytes>>,
) -> Response<MockBody> {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let name = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
    let mut world = world.lock().unwrap();
    if let Some(pod) = path.strip_suffix("/log") {
        let pod = name(pod);
        world.requests.push(format!("{pod}?{query}"));
        let stream = |line: &str, open: bool| {
            let first = futures_util::stream::iter([Ok::<_, Infallible>(Frame::data(
                Bytes::from(format!("{line}\n")),
            ))]);
            let body = if open {
                StreamBody::new(first.chain(futures_util::stream::pending()).boxed())
            } else {
                StreamBody::new(first.boxed())
            };
            Response::new(body.boxed_unsync())
        };
        return match world.logs.get(&pod).cloned() {
            Some(Log::Open(line)) => stream(line, true),
            Some(Log::Ended(line)) => stream(line, false),
            Some(Log::Refused(code, message)) => respond(code, &failure(code, message)),
            None => respond(404, &failure(404, "no such pod")),
        };
    }
    if path.contains("/replicasets/") {
        let (code, body) = &world.replica_sets[&name(&path)];
        return respond(*code, body);
    }
    if query.contains("watch=true") {
        let receiver = watch.take().expect("the watch is not renewed");
        let frames = futures_util::stream::unfold(receiver, |mut receiver| async {
            let bytes = receiver.recv().await?;
            Some((Ok::<_, Infallible>(Frame::data(bytes)), receiver))
        });
        return Response::new(StreamBody::new(frames).boxed_unsync());
    }
    let pods = if query.contains("fieldSelector") && !world.taken_over.is_empty() {
        &world.taken_over
    } else {
        &world.pods
    };
    respond(
        200,
        &json!({"metadata": {"resourceVersion": "10"}, "items": pods}),
    )
}

struct Run {
    world: Shared,
    events: mpsc::UnboundedSender<Bytes>,
    selections: mpsc::UnboundedSender<LogSourceSelection>,
}

impl Run {
    /// A Pod that joins or leaves does so in later lists too.
    fn event(&self, kind: &str, pod: &Pod) {
        {
            let pods = &mut self.world.lock().unwrap().pods;
            match kind {
                "ADDED" => pods.push(pod.clone()),
                "DELETED" => pods.retain(|known| known.metadata.uid != pod.metadata.uid),
                _ => {}
            }
        }
        let event = json!({"type": kind, "object": pod});
        self.events.send(Bytes::from(format!("{event}\n"))).unwrap();
    }

    /// The last report as `name/uid/container` with the state.
    fn sources(&self) -> Map<String, LogSourceState> {
        let world = self.world.lock().unwrap();
        let sources = world
            .received
            .iter()
            .rev()
            .find_map(|message| match message {
                StreamMessage::LogSources { sources, .. } => Some(sources.clone()),
                _ => None,
            });
        sources
            .expect("a source report")
            .into_iter()
            .map(|state| {
                let uid = state.pod_uid.as_deref().unwrap_or_default();
                (
                    format!("{}/{uid}/{}", state.pod_name, state.container),
                    state,
                )
            })
            .collect()
    }

    fn status(&self, source: &str) -> LogSourceStatus {
        let sources = self.sources();
        sources
            .get(source)
            .unwrap_or_else(|| panic!("no {source} in {sources:?}"))
            .status
    }

    fn log_requests(&self, pod: &str) -> Vec<String> {
        let world = self.world.lock().unwrap();
        world
            .requests
            .iter()
            .filter(|request| request.starts_with(&format!("{pod}?")))
            .cloned()
            .collect()
    }

    /// Each line with the UID it is labelled with.
    fn lines(&self) -> Vec<(String, String)> {
        let world = self.world.lock().unwrap();
        world
            .received
            .iter()
            .filter_map(|message| match message {
                StreamMessage::LogLine { line, source, .. } => Some((
                    source.as_ref()?.pod_uid.clone().unwrap_or_default(),
                    line.clone(),
                )),
                _ => None,
            })
            .collect()
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_secs(5)).await;
}

/// Runs the stream against `world` while `check` drives it.
async fn run<F: Future<Output = ()>>(
    world: World,
    owner: PodOwner,
    selection: LogSourceSelection,
    check: impl FnOnce(Arc<Run>) -> F,
) {
    let world = Arc::new(Mutex::new(world));
    let (service, mut requests) = tower_test::mock::pair::<Request<Body>, Response<MockBody>>();
    let (events, receiver) = mpsc::unbounded_channel();
    let state = Arc::clone(&world);
    let server = tokio::spawn(async move {
        let mut watch = Some(receiver);
        while let Some((request, reply)) = requests.next_request().await {
            reply.send_response(answer(&state, &request, &mut watch));
        }
    });
    let client = Client::new(service, "default");
    let pods = Api::namespaced(client.clone(), "default");
    let mut logs = aggregate_logs(client);
    let (selections, receiver) = mpsc::unbounded_channel();
    logs.selections = receiver;
    logs.selection = selection;
    logs.report = true;
    logs.pods = PodSources::for_owner(owner);
    let sink = Arc::clone(&world);
    logs.channel = Channel::new(move |message| {
        sink.lock().unwrap().received.push(message);
        Ok(())
    });
    let run = Arc::new(Run {
        world,
        events,
        selections,
    });
    tokio::select! {
        () = logs.watch_pods(&pods, "app=api") => panic!("the log stream ended"),
        () = check(run) => {},
    }
    server.abort();
}

fn pinned(uids: &[&str]) -> LogSourceSelection {
    LogSourceSelection {
        pods: LogPodSelection::Pinned {
            uids: uids.iter().map(|uid| (*uid).to_owned()).collect(),
        },
        ..Default::default()
    }
}

fn without_pods(uids: &[&str]) -> LogSourceSelection {
    LogSourceSelection {
        pods: LogPodSelection::Follow {
            excluded: uids.iter().map(|uid| (*uid).to_owned()).collect(),
        },
        ..Default::default()
    }
}

// Failure modes: a Pod replaced under the same name keeps the old identity, a denied source
// goes unnamed, or a rollout restarts the streams of the Pods that stay.
#[tokio::test(start_paused = true)]
async fn a_rollout_names_every_pod_and_only_follow_attaches_a_replacement() {
    for follow in [true, false] {
        let world = World {
            pods: vec![
                pod_uid("api-0", "old", &["app"]),
                pod_uid("api-1", "stays", &["app"]),
                pod_uid("api-2", "denied", &["app"]),
            ],
            logs: Map::from([
                ("api-0".into(), Log::Open("old line")),
                ("api-1".into(), Log::Open("steady line")),
                ("api-2".into(), Log::Refused(403, "pods/log is forbidden")),
            ]),
            ..Default::default()
        };
        let selection = if follow {
            LogSourceSelection::default()
        } else {
            pinned(&["old", "stays", "denied"])
        };
        run(
            world,
            PodOwner::Selector,
            selection,
            async |run: Arc<Run>| {
                settle().await;
                assert_eq!(run.status("api-0/old/app"), LogSourceStatus::Streaming);
                assert_eq!(run.status("api-2/denied/app"), LogSourceStatus::Denied);
                assert!(!run.sources()["api-1/stays/app"].joined);

                run.event("DELETED", &pod_uid("api-0", "old", &["app"]));
                run.world
                    .lock()
                    .unwrap()
                    .logs
                    .insert("api-0".into(), Log::Open("new line"));
                run.event("ADDED", &pod_uid("api-0", "new", &["app"]));
                settle().await;
                assert_eq!(run.status("api-0/old/app"), LogSourceStatus::Left);
                let joined = &run.sources()["api-0/new/app"];
                assert!(joined.joined && joined.joined_at.is_some());
                assert_eq!(
                    run.log_requests("api-1").len(),
                    1,
                    "the steady stream restarted"
                );
                let mut lines = run.lines();
                lines.sort();
                let mut expected = vec![
                    ("old".to_owned(), "old line".to_owned()),
                    ("stays".to_owned(), "steady line".to_owned()),
                ];
                if follow {
                    assert_eq!(run.status("api-0/new/app"), LogSourceStatus::Streaming);
                    expected.insert(0, ("new".into(), "new line".into()));
                } else {
                    assert_eq!(run.status("api-0/new/app"), LogSourceStatus::NotFollowed);
                }
                assert_eq!(lines, expected);
            },
        )
        .await;
    }
}

// Failure modes: a Pod in its grace period is reported as gone while it still logs, one that was
// never read is started, or an ended one is read again.
#[tokio::test(start_paused = true)]
async fn a_terminating_pod_is_read_until_it_is_deleted() {
    let names: Vec<_> = (0..51).map(|index| format!("api-{index:02}")).collect();
    let terminating = |name: &str| {
        let mut pod = pod_uid(name, name, &["app"]);
        pod.metadata.deletion_timestamp =
            Some(Time(k8s_openapi::jiff::Timestamp::from_second(0).unwrap()));
        pod
    };
    let mut pods: Vec<_> = names
        .iter()
        .map(|name| pod_uid(name, name, &["app"]))
        .collect();
    pods.push(terminating("unread"));
    let mut logs: Map<_, _> = names
        .iter()
        .map(|name| (name.clone(), Log::Open("line")))
        .collect();
    logs.insert("api-01".into(), Log::Ended("line"));
    let world = World {
        pods,
        logs,
        ..Default::default()
    };
    run(
        world,
        PodOwner::Selector,
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            settle().await;
            assert_eq!(run.status("api-50/api-50/app"), LogSourceStatus::OverLimit);
            let ended_reads = run.log_requests("api-01").len();
            // The ended Pod first: an event of another Pod may still retry it before that.
            for name in ["api-01", "api-00", "unread"] {
                run.event("MODIFIED", &terminating(name));
                run.event("MODIFIED", &terminating(name));
            }
            settle().await;
            assert_eq!(run.status("api-00/api-00/app"), LogSourceStatus::Streaming);
            assert_eq!(run.log_requests("api-00").len(), 1);
            assert_eq!(run.status("api-01/api-01/app"), LogSourceStatus::Ended);
            assert_eq!(run.log_requests("api-01").len(), ended_reads);
            assert_eq!(run.log_requests("unread"), Vec::<String>::new());
            assert_eq!(run.status("api-50/api-50/app"), LogSourceStatus::OverLimit);
            // The place at the limit is free once the Pod is deleted.
            run.event("DELETED", &terminating("api-00"));
            settle().await;
            assert_eq!(run.status("api-00/api-00/app"), LogSourceStatus::Left);
            assert_eq!(run.status("api-50/api-50/app"), LogSourceStatus::Streaming);
        },
    )
    .await;
}

#[test]
fn a_relist_keeps_a_known_terminating_pod_until_it_is_omitted() {
    let terminating = |uid: &str| {
        let mut pod = pod_uid("api", uid, &["app"]);
        pod.metadata.deletion_timestamp =
            Some(Time(k8s_openapi::jiff::Timestamp::from_second(0).unwrap()));
        pod
    };
    let mut sources = PodSources::from_pods(&[pod_uid("api", "old", &["app"])]);
    let read = sources.selected();
    let active =
        |sources: &PodSources| sources.select(&LogSourceSelection::default(), &read).active;
    sources.replace(&[terminating("old")]);
    assert_eq!(active(&sources), read);
    assert_eq!(sources.total(), 1);
    sources.replace(&[terminating("new")]);
    assert_eq!(sources.total(), 0);
    sources = PodSources::from_pods(&[pod_uid("api", "old", &["app"])]);
    sources.replace(&[]);
    assert_eq!(active(&sources), Vec::<LogSourceKey>::new());
    assert_eq!(sources.total(), 0);
}

// Failure mode: the lines of a recreated Pod are labelled with the old one, or stop when the
// late deletion of the old one arrives.
#[test]
fn a_recreated_pod_replaces_its_namesake_and_survives_its_late_deletion() {
    let [old, new] = ["old", "new"].map(|uid| pod_uid("api", uid, &["app"]));
    let recreated = PodSources::from_pods(std::slice::from_ref(&new)).selected();
    let mut sources = PodSources::from_pods(std::slice::from_ref(&old));
    assert!(sources.apply(WatchEvent::Modified(new.clone())));
    assert_eq!(sources.selected(), recreated);
    assert!(!sources.apply(WatchEvent::Deleted(old)));
    assert_eq!(sources.selected(), recreated);
    assert!(sources.apply(WatchEvent::Deleted(new)));
    assert_eq!(sources.total(), 0);
}

// Failure mode: a container that had not started counts as attached, so its retry asks for no
// tail and the first lines of a joining Pod are lost.
#[tokio::test(start_paused = true)]
async fn a_waiting_container_replays_its_tail_once_it_starts() {
    let api = pod_uid("api", "one", &["app"]);
    let world = World {
        pods: vec![api.clone()],
        logs: Map::from([(
            "api".into(),
            Log::Refused(
                400,
                "container \"app\" is waiting to start: ContainerCreating",
            ),
        )]),
        ..Default::default()
    };
    run(
        world,
        PodOwner::Selector,
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            settle().await;
            assert_eq!(run.status("api/one/app"), LogSourceStatus::Waiting);
            run.world
                .lock()
                .unwrap()
                .logs
                .insert("api".into(), Log::Ended("first line"));
            run.event("MODIFIED", &api);
            settle().await;
            let requests = run.log_requests("api");
            assert!(requests[1].contains("tailLines=10"), "{requests:?}");
            assert_eq!(run.status("api/one/app"), LogSourceStatus::Ended);
            assert!(!run.sources()["api/one/app"].gap);

            // A second read of the same container cannot tell what it missed.
            run.event("MODIFIED", &api);
            settle().await;
            assert!(run.log_requests("api")[2].contains("tailLines=0"));
            let reopened = &run.sources()["api/one/app"];
            assert!(reopened.gap && reopened.gap_at.is_some());
        },
    )
    .await;
}

// Failure mode: the name was taken over between a log ending and its retry, so the
// replacement's lines are shown as the old Pod's.
#[tokio::test(start_paused = true)]
async fn a_retry_never_reads_a_replacement_as_the_old_pod() {
    let api = pod_uid("api", "old", &["app"]);
    let world = World {
        pods: vec![api.clone()],
        logs: Map::from([("api".into(), Log::Ended("old line"))]),
        ..Default::default()
    };
    run(
        world,
        PodOwner::Selector,
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            settle().await;
            {
                let mut world = run.world.lock().unwrap();
                world.pods = vec![pod_uid("api", "new", &["app"])];
                world.logs.insert("api".into(), Log::Open("new line"));
            }
            // The watch still reports the old Pod when the retry runs.
            run.event("MODIFIED", &api);
            settle().await;
            assert_eq!(run.lines(), [("old".to_owned(), "old line".to_owned())]);
            assert_eq!(run.status("api/old/app"), LogSourceStatus::Failed);
        },
    )
    .await;
}

// Failure modes: the name was taken over between the first list and the first read, or a line
// does not say which run of the container wrote it.
#[tokio::test(start_paused = true)]
async fn a_first_read_is_bound_to_the_listed_pod_and_names_the_run() {
    let mut api = pod_uid("api", "one", &["app"]);
    api.status = Some(
        serde_json::from_value(json!({"containerStatuses": [{
            "name": "app", "image": "", "imageID": "", "ready": true, "restartCount": 2
        }]}))
        .unwrap(),
    );
    for taken_over in [false, true] {
        let world = World {
            pods: vec![api.clone()],
            logs: Map::from([("api".into(), Log::Open("line"))]),
            taken_over: if taken_over {
                vec![pod_uid("api", "two", &["app"])]
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        run(
            world,
            PodOwner::Selector,
            LogSourceSelection::default(),
            async |run: Arc<Run>| {
                settle().await;
                let state = &run.sources()["api/one/app"];
                if taken_over {
                    assert!(run.lines().is_empty(), "{:?}", run.lines());
                    assert_eq!(state.status, LogSourceStatus::Failed);
                    assert_eq!(state.message.as_deref(), Some("The Pod was replaced."));
                    return;
                }
                assert_eq!(state.restart, Some(2));
                let world = run.world.lock().unwrap();
                let restart = world.received.iter().find_map(|message| match message {
                    StreamMessage::LogLine { source, .. } => source.as_ref()?.restart,
                    _ => None,
                });
                assert_eq!(restart, Some(2));
            },
        )
        .await;
    }
}

// Failure modes: a selection change restarts the streams that stay, or a source that comes
// back shows no earlier lines.
#[tokio::test(start_paused = true)]
async fn a_selection_change_only_touches_the_sources_it_names() {
    let world = World {
        pods: vec![
            pod_uid("api-0", "a", &["app", "proxy"]),
            pod_uid("api-1", "b", &["app"]),
        ],
        logs: Map::from([
            ("api-0".into(), Log::Open("zero")),
            ("api-1".into(), Log::Open("one")),
        ]),
        ..Default::default()
    };
    run(
        world,
        PodOwner::Selector,
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            settle().await;
            assert_eq!(run.log_requests("api-0").len(), 2);
            let mut selection = without_pods(&["b"]);
            selection.excluded_containers = vec!["proxy".into()];
            run.selections.send(selection).unwrap();
            settle().await;
            assert_eq!(run.status("api-0/a/app"), LogSourceStatus::Streaming);
            assert_eq!(run.status("api-0/a/proxy"), LogSourceStatus::Excluded);
            assert_eq!(run.status("api-1/b/app"), LogSourceStatus::Excluded);
            // Leaving and returning in one burst must still replay the tail.
            run.selections.send(LogSourceSelection::default()).unwrap();
            settle().await;
            assert_eq!(run.status("api-1/b/app"), LogSourceStatus::Streaming);
            let requests = run.log_requests("api-1");
            assert_eq!(requests.len(), 2);
            assert!(requests[1].contains("tailLines=10"), "{requests:?}");
            assert_eq!(run.log_requests("api-0").len(), 3, "api-0/app restarted");
        },
    )
    .await;
}

// Failure modes: sources over the limit are silently dropped, or a Pod that joins with an
// earlier name takes the place of a stream that is already read.
#[tokio::test(start_paused = true)]
async fn the_stream_limit_is_reported_and_keeps_running_streams() {
    let names: Vec<_> = (0..52).map(|index| format!("api-{index:02}")).collect();
    let world = World {
        pods: names
            .iter()
            .map(|name| pod_uid(name, name, &["app"]))
            .collect(),
        logs: names
            .iter()
            .chain([&"aaa".to_owned()])
            .map(|name| (name.clone(), Log::Open("line")))
            .collect(),
        ..Default::default()
    };
    run(
        world,
        PodOwner::Selector,
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            settle().await;
            run.event("ADDED", &pod_uid("aaa", "aaa", &["app"]));
            settle().await;
            let count = |status| {
                let sources = run.sources();
                sources
                    .values()
                    .filter(|state| state.status == status)
                    .count()
            };
            assert_eq!(
                count(LogSourceStatus::Streaming),
                MAX_AGGREGATED_LOG_SOURCES
            );
            assert_eq!(count(LogSourceStatus::OverLimit), 3);
            assert_eq!(run.status("aaa/aaa/app"), LogSourceStatus::OverLimit);
            // Leaving one out makes room for the next.
            run.selections.send(without_pods(&["api-00"])).unwrap();
            settle().await;
            assert_eq!(run.status("aaa/aaa/app"), LogSourceStatus::Streaming);
            assert_eq!(
                count(LogSourceStatus::Streaming),
                MAX_AGGREGATED_LOG_SOURCES
            );
        },
    )
    .await;
}

// Failure modes: a Pod of another Deployment with matching labels is read as this one's, Pods
// whose owner cannot be read are shown as verified, or following attaches such a Pod.
#[tokio::test(start_paused = true)]
async fn deployment_pods_are_verified_by_controller_uid() {
    let owned_by = |kind: &str, name: &str, uid: &str| {
        serde_json::from_value(json!([{
            "apiVersion": "apps/v1", "kind": kind, "name": name, "uid": uid, "controller": true
        }]))
        .unwrap()
    };
    let owned_pod = |name: &str, set: &str| {
        let mut pod = pod_uid(name, name, &["app"]);
        pod.metadata.owner_references = Some(owned_by("ReplicaSet", set, set));
        pod
    };
    let set = |name: &str, deployment: &str| {
        let owners: serde_json::Value =
            serde_json::to_value(owned_by("Deployment", "api", deployment)
                as Vec<k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference>)
            .unwrap();
        json!({"metadata": {"name": name, "uid": name, "ownerReferences": owners}})
    };
    let world = World {
        pods: vec![
            owned_pod("api-mine", "mine"),
            owned_pod("api-stale", "stale"),
            owned_pod("api-early", "hidden"),
            pod_uid("api-loose", "loose", &["app"]),
        ],
        logs: [
            "api-mine",
            "api-stale",
            "api-early",
            "api-loose",
            "api-hidden",
            "api-slow",
            "web-1",
            "web-2",
        ]
        .map(|name| (name.to_owned(), Log::Open("line")))
        .into(),
        replica_sets: Map::from([
            ("mine".into(), (200, set("mine", "live"))),
            ("stale".into(), (200, set("stale", "deleted"))),
            (
                "hidden".into(),
                (403, failure(403, "replicasets is forbidden")),
            ),
            ("slow".into(), (500, failure(500, "try again"))),
            ("web".into(), (500, failure(500, "try again"))),
        ]),
        ..Default::default()
    };
    run(
        world,
        PodOwner::deployment("live".into()),
        LogSourceSelection::default(),
        async |run: Arc<Run>| {
            let unverified = || {
                let world = run.world.lock().unwrap();
                world
                    .received
                    .iter()
                    .rev()
                    .find_map(|message| match message {
                        StreamMessage::LogSources { unverified, .. } => Some(unverified.clone()),
                        _ => None,
                    })
                    .flatten()
            };
            settle().await;
            let mut sources: Vec<_> = run.sources().into_keys().collect();
            sources.sort();
            assert_eq!(
                sources,
                ["api-early/api-early/app", "api-mine/api-mine/app"]
            );
            assert_eq!(unverified().as_deref(), Some("ReplicaSets cannot be read"));

            // The Pods of the first list are what the user opened. A later one is not.
            for (name, set) in [("api-hidden", "hidden"), ("api-slow", "slow")] {
                run.event("ADDED", &owned_pod(name, set));
            }
            settle().await;
            for name in ["api-hidden", "api-slow"] {
                let state = &run.sources()[&format!("{name}/{name}/app")];
                assert_eq!(state.status, LogSourceStatus::Unverified);
                assert!(state.message.is_some());
                assert_eq!(run.log_requests(name), Vec::<String>::new());
            }

            // A later read that names this Deployment attaches it.
            run.world
                .lock()
                .unwrap()
                .replica_sets
                .insert("slow".into(), (200, set("slow", "live")));
            run.event("MODIFIED", &owned_pod("api-slow", "slow"));
            settle().await;
            assert_eq!(
                run.status("api-slow/api-slow/app"),
                LogSourceStatus::Streaming
            );

            // One that names another Deployment drops every Pod of the ReplicaSet at once.
            for name in ["web-1", "web-2"] {
                run.event("ADDED", &owned_pod(name, "web"));
            }
            settle().await;
            assert_eq!(run.status("web-2/web-2/app"), LogSourceStatus::Unverified);
            run.world
                .lock()
                .unwrap()
                .replica_sets
                .insert("web".into(), (200, set("web", "other")));
            run.event("MODIFIED", &owned_pod("web-1", "web"));
            settle().await;
            for name in ["web-1", "web-2"] {
                assert!(!run.sources().contains_key(&format!("{name}/{name}/app")));
                assert_eq!(run.log_requests(name), Vec::<String>::new());
            }

            // The user can still choose the Pod itself.
            run.selections.send(pinned(&["api-hidden"])).unwrap();
            settle().await;
            assert_eq!(
                run.status("api-hidden/api-hidden/app"),
                LogSourceStatus::Streaming
            );
        },
    )
    .await;
}
