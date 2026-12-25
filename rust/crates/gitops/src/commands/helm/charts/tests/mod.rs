//! Every test talks to one local listener that plays all hosts. The names resolve to the addresses
//! that the test gives them, so the address check sees those and not the listener.
mod archives;
mod fetching;
mod registries;
mod sessions;
mod units;

use super::*;
use crate::commands::helpers::sha256_hex;
use flate2::{Compression, write::GzEncoder};
use kubecove_kube::commands::SessionScope;
use std::collections::HashMap;
use std::future::Future;
use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

const PUBLIC: &str = "93.184.215.14";
const PASSWORD: &str = "hunter2-registry";
/// `Basic` of `ci:hunter2-registry`.
const BASIC: &str = "Basic Y2k6aHVudGVyMi1yZWdpc3RyeQ==";

#[derive(Clone, Default)]
pub(super) struct Fixture {
    names: Arc<HashMap<&'static str, IpAddr>>,
    listener: Option<SocketAddr>,
}

impl Fixture {
    pub(super) fn look_up(&self, host: &str, port: u16) -> Vec<SocketAddr> {
        let address = self.names.get(host);
        address
            .map(|address| SocketAddr::new(*address, port))
            .into_iter()
            .collect()
    }

    pub(super) fn connect_to(&self, _checked: Vec<SocketAddr>) -> Vec<SocketAddr> {
        self.listener.into_iter().collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    host: String,
    path: String,
    authorization: Option<String>,
}

enum Reply {
    Ok(Vec<u8>),
    /// A body without a length, as from a source that hides how much it will send.
    Unsized(Vec<u8>),
    /// A body with one more header line.
    With(String, Vec<u8>),
    Head(u16, String),
    Hang,
}

impl Reply {
    fn redirect(location: &str) -> Self {
        Self::Head(302, format!("Location: {location}\r\n"))
    }

    fn not_found() -> Self {
        Self::Head(404, String::new())
    }
}

struct Sources {
    store: HelmChartStore,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Sources {
    async fn new(
        names: &[(&'static str, &str)],
        answer: impl Fn(&Seen) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fixture = Fixture {
            names: Arc::new(
                names
                    .iter()
                    .map(|(name, address)| (*name, address.parse().unwrap()))
                    .collect(),
            ),
            listener: Some(listener.local_addr().unwrap()),
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, answer) = (Arc::clone(&log), Arc::clone(&answer));
                tokio::spawn(async move { serve(stream, &log, &*answer).await });
            }
        });
        Self {
            store: HelmChartStore::with_fixture(fixture),
            seen,
        }
    }

    fn approve(&self, url: &str, credentials: bool) -> String {
        self.store.approve(approval(url, credentials)).unwrap().id
    }

    async fn fetch(
        &self,
        source: &str,
        chart: &str,
        version: &str,
    ) -> Result<download::Fetched, failure::Failure> {
        let source = self.store.source(source).unwrap();
        download::chart(&self.store, &source, chart, version).await
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The Authorization headers that `host` got.
    fn sent_to(&self, host: &str) -> Vec<Option<String>> {
        self.seen()
            .into_iter()
            .filter(|seen| seen.host == host)
            .map(|seen| seen.authorization)
            .collect()
    }
}

async fn serve(
    mut stream: TcpStream,
    log: &Mutex<Vec<Seen>>,
    answer: &(impl Fn(&Seen) -> Reply + Sync),
) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => return,
        }
    }
    let head = String::from_utf8(head).unwrap();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then(|| value.to_owned())
        })
    };
    let seen = Seen {
        host: header("host").unwrap(),
        path: head.split(' ').nth(1).unwrap().to_owned(),
        authorization: header("authorization"),
    };
    log.lock().unwrap().push(seen.clone());
    let (head, body) = match answer(&seen) {
        Reply::Ok(body) => (
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n", body.len()),
            body,
        ),
        Reply::With(headers, body) => (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{headers}\r\n",
                body.len()
            ),
            body,
        ),
        Reply::Unsized(body) => ("HTTP/1.1 200 OK\r\n".to_owned(), body),
        Reply::Head(status, headers) => (
            format!("HTTP/1.1 {status} Answer\r\nContent-Length: 0\r\n{headers}"),
            Vec::new(),
        ),
        Reply::Hang => return std::future::pending().await,
    };
    // The client closes early when a body is too large.
    let _ = stream
        .write_all(format!("{head}Connection: close\r\n\r\n").as_bytes())
        .await;
    let _ = stream.write_all(&body).await;
}

fn approval(url: &str, credentials: bool) -> HelmChartSourceApproval {
    HelmChartSourceApproval {
        name: "Charts".into(),
        url: url.into(),
        username: credentials.then(|| "ci".into()),
        password: credentials.then(|| PASSWORD.into()),
    }
}

async fn on_server<T>(work: impl Future<Output = T>) -> T {
    SessionScope::new(None).run(work).await
}

/// A small chart archive.
fn chart_archive() -> Vec<u8> {
    let content = b"apiVersion: v2\nname: demo\nversion: 1.0.0\n";
    let mut tar = tar_header("demo/Chart.yaml", content.len());
    tar.extend_from_slice(content);
    tar.resize(1024, 0);
    tar.extend([0; 1024]);
    gzip(&tar)
}

fn tar_header(name: &str, size: usize) -> Vec<u8> {
    let mut header = vec![0; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    header
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// An index with `demo` 1.0.0 at `url`.
fn index_of(url: &str, digest: &str) -> Vec<u8> {
    format!(
        "apiVersion: v1\nentries:\n  demo:\n  - version: 1.0.0\n    digest: {digest}\n    urls: ['{url}']\n"
    )
    .into_bytes()
}

fn failure_of<T>(result: Result<T, failure::Failure>) -> failure::Failure {
    result.err().expect("a failure")
}
