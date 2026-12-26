//! One bounded GET to a chart source.
//!
//! It follows redirects itself, so that every hop is checked: https only, no credentials outside
//! the first origin and, on a server, a connection only to an address that was checked.
use super::address::is_public;
use super::failure::Failure;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, LOCATION};
use reqwest::{Client, StatusCode, Url};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_REDIRECTS: usize = 5;

/// The connections of one operation.
pub(super) struct Http {
    /// Set on a server, where a user's address must not reach the operator's network.
    pub(super) guarded: bool,
    /// The client of the last origin, for the pages of a list. It keeps its checked addresses.
    pub(super) last: Mutex<Option<(String, Client)>>,
    #[cfg(test)]
    pub(super) fixture: super::tests::Fixture,
}

pub(super) struct Ask<'a> {
    pub(super) url: Url,
    pub(super) accept: &'static str,
    /// Sent to the origin of `url` and dropped for good at the first redirect to another one.
    pub(super) authorization: Option<&'a HeaderValue>,
    pub(super) max_bytes: usize,
    pub(super) too_large: &'static str,
}

pub(super) struct Answer {
    pub(super) status: StatusCode,
    pub(super) headers: HeaderMap,
    /// Empty when `status` is not a success.
    pub(super) body: Vec<u8>,
    /// False after a redirect to another origin.
    pub(super) from_asked_origin: bool,
}

impl Answer {
    pub(super) fn success(self) -> Result<Self, Failure> {
        match self.status {
            status if status.is_success() => Ok(self),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Failure::Denied),
            StatusCode::NOT_FOUND | StatusCode::GONE => Err(Failure::NotFound),
            status => Err(Failure::Status(status.as_u16())),
        }
    }
}

impl Http {
    /// The caller sets the time limit for the whole operation.
    pub(super) async fn get(&self, ask: Ask<'_>) -> Result<Answer, Failure> {
        let asked_origin = ask.url.origin();
        let mut from_asked_origin = true;
        let mut url = ask.url;

        for _ in 0..=MAX_REDIRECTS {
            if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
                return Err(Failure::Redirected);
            }
            from_asked_origin &= url.origin() == asked_origin;

            let mut request = self
                .client(&url)
                .await?
                .get(wire_url(&url))
                .header(ACCEPT, ask.accept);
            if let Some(authorization) = ask.authorization.filter(|_| from_asked_origin) {
                request = request.header(AUTHORIZATION, authorization.clone());
            }
            let response = request.send().await.map_err(|error| failed(&error))?;

            if !is_redirect(response.status()) {
                let status = response.status();
                let headers = response.headers().clone();
                let body = if status.is_success() {
                    read(response, ask.max_bytes, ask.too_large).await?
                } else {
                    Vec::new()
                };
                return Ok(Answer {
                    status,
                    headers,
                    body,
                    from_asked_origin,
                });
            }
            url = response
                .headers()
                .get(LOCATION)
                .and_then(|location| location.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .ok_or(Failure::Redirected)?;
        }
        Err(Failure::Redirected)
    }

    async fn client(&self, url: &Url) -> Result<Client, Failure> {
        let origin = url.origin().ascii_serialization();
        let last = self.last().clone();
        if let Some((_, client)) = last.filter(|(known, _)| *known == origin) {
            return Ok(client);
        }
        let client = self.new_client(url).await?;
        *self.last() = Some((origin, client.clone()));
        Ok(client)
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Option<(String, Client)>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A client for one origin. On a server it can connect to the checked addresses and nowhere else,
    /// so neither a second DNS answer nor a proxy changes the destination.
    async fn new_client(&self, url: &Url) -> Result<Client, Failure> {
        crate::install_tls_provider();
        let mut builder = Client::builder()
            .user_agent("KubeCove")
            .https_only(!cfg!(test))
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .connect_timeout(CONNECT_TIMEOUT);
        if self.guarded || cfg!(test) {
            let addresses = self.resolve(url).await?;
            if self.guarded && !addresses.iter().all(|address| is_public(address.ip())) {
                return Err(Failure::PrivateAddress);
            }
            #[cfg(test)]
            let addresses = self.fixture.connect_to(addresses);
            builder = builder.no_proxy().dns_resolver(Checked(addresses));
        }
        builder.build().map_err(|error| failed(&error))
    }

    async fn resolve(&self, url: &Url) -> Result<Vec<SocketAddr>, Failure> {
        let host = url.host_str().ok_or(Failure::Unreachable)?;
        let port = url.port_or_known_default().ok_or(Failure::Unreachable)?;
        if let Some(address) = literal_address(host) {
            return Ok(vec![SocketAddr::new(address, port)]);
        }
        let addresses = self.look_up(host, port).await?;
        if addresses.is_empty() {
            return Err(Failure::Unreachable);
        }
        Ok(addresses)
    }

    #[cfg(not(test))]
    async fn look_up(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, Failure> {
        tokio::net::lookup_host((host, port))
            .await
            .map(Iterator::collect)
            .map_err(|_| Failure::Unreachable)
    }

    #[cfg(test)]
    fn look_up(
        &self,
        host: &str,
        port: u16,
    ) -> impl Future<Output = Result<Vec<SocketAddr>, Failure>> + use<> {
        std::future::ready(Ok(self.fixture.look_up(host, port)))
    }
}

/// The address in a URL's host when it is not a name. The URL parser already turned forms such as
/// `0x7f.1` into plain IPv4.
pub(super) fn literal_address(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']']).parse().ok()
}

/// Answers every name with the addresses that were checked for this origin.
struct Checked(Vec<SocketAddr>);

impl Resolve for Checked {
    fn resolve(&self, _name: Name) -> Resolving {
        let addresses: Addrs = Box::new(self.0.clone().into_iter());
        Box::pin(std::future::ready(Ok::<
            Addrs,
            Box<dyn std::error::Error + Send + Sync>,
        >(addresses)))
    }
}

#[cfg(not(test))]
fn wire_url(url: &Url) -> Url {
    url.clone()
}

/// The fixture speaks plain HTTP. Everything before the socket still sees https.
#[cfg(test)]
fn wire_url(url: &Url) -> Url {
    Url::parse(&url.as_str().replacen("https", "http", 1)).expect("wire URL")
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

async fn read(
    mut response: reqwest::Response,
    max_bytes: usize,
    too_large: &'static str,
) -> Result<Vec<u8>, Failure> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(Failure::TooLarge(too_large));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| failed(&error))? {
        if chunk.len() > max_bytes - body.len() {
            return Err(Failure::TooLarge(too_large));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Drops the error itself: it holds the URL.
fn failed(error: &reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::TimedOut
    } else {
        Failure::Unreachable
    }
}
