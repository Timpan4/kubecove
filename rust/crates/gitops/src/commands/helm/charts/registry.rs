//! Charts in an OCI registry, by the distribution specification.
use super::archive::{ARCHIVE_TOO_LARGE, MAX_ARCHIVE_BYTES, parse_digest};
use super::failure::Failure;
use super::http::{Answer, Ask, Http};
use super::source::{Source, origin};
use super::version::Version;
use crate::commands::helpers::sha256_hex;
use crate::models::HelmChartVersion;
use reqwest::header::{HeaderMap, HeaderValue, LINK, WWW_AUTHENTICATE};
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use std::cmp::Reverse;

const MANIFEST_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const CHART_TYPES: [&str; 2] = [
    "application/vnd.cncf.helm.chart.content.v1.tar+gzip",
    // Helm wrote this one before version 3.7.
    "application/tar+gzip",
];
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 256 * 1024;
const MAX_TAG_PAGES: usize = 50;
const MAX_TAGS: usize = 50_000;
const MAX_VERSIONS: usize = 1_000;
const NOT_A_CHART: &str = "This tag is not a Helm chart.";
const UNREADABLE: Failure = Failure::Unreadable("Its answer is not from an OCI registry.");

/// One chart in a registry, for one operation. The registry's token ends with it.
pub(super) struct Repository<'a> {
    http: &'a Http,
    source: &'a Source,
    path: &'a str,
    /// Origins that may get the source's credentials for a sign-in, besides its own.
    approved: &'a [String],
    token: Option<HeaderValue>,
    signed_in: bool,
    withheld_from: Option<String>,
}

#[derive(Deserialize)]
struct TagList {
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Manifest {
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layer {
    media_type: String,
    digest: String,
    size: u64,
}

#[derive(Deserialize)]
struct Token {
    token: Option<String>,
    access_token: Option<String>,
}

impl<'a> Repository<'a> {
    pub(super) fn new(
        http: &'a Http,
        source: &'a Source,
        path: &'a str,
        approved: &'a [String],
    ) -> Self {
        Self {
            http,
            source,
            path,
            approved,
            token: None,
            signed_in: false,
            withheld_from: None,
        }
    }

    /// The tags that are versions, newest first. Other tags belong to signatures and the like.
    pub(super) async fn versions(&mut self) -> Result<Vec<HelmChartVersion>, Failure> {
        let first = self.url("tags/list?n=1000")?;
        let mut next = Some(first.clone());
        let mut found: Vec<(Version, String)> = Vec::new();
        let mut pages = 0;
        while let Some(url) = next {
            pages += 1;
            if pages > MAX_TAG_PAGES || found.len() > MAX_TAGS {
                return Err(Failure::TooLarge("The chart has too many tags to list."));
            }
            let answer = self.get(&url, "application/json", MAX_JSON_BYTES).await?;
            let list: TagList = serde_json::from_slice(&answer.body).map_err(|_| UNREADABLE)?;
            let tags = list.tags.unwrap_or_default().into_iter();
            found.extend(tags.filter(|tag| is_tag(tag)).filter_map(|tag| {
                let version = tag.replace('_', "+");
                Version::parse(&version).map(|key| (key, version))
            }));
            next = next_page(&url, &answer.headers)?;
            // The token must not follow the list to another place.
            if next
                .as_ref()
                .is_some_and(|next| origin(next) != origin(&first) || next.path() != first.path())
            {
                return Err(UNREADABLE);
            }
        }
        found.sort_by_cached_key(|(key, _)| Reverse(key.clone()));
        found.dedup_by(|(_, left), (_, right)| left == right);
        Ok(found
            .into_iter()
            .take(MAX_VERSIONS)
            .map(|(_, version)| HelmChartVersion {
                version,
                app_version: None,
                created_at: None,
                deprecated: false,
            })
            .collect())
    }

    /// The archive and its published digest. The caller compares them.
    pub(super) async fn archive(&mut self, version: &str) -> Result<(Vec<u8>, String), Failure> {
        // A tag cannot have a plus sign, so Helm writes an underscore.
        let tag = version.replace('+', "_");
        if !is_tag(&tag) {
            return Err(Failure::NotFound);
        }
        let url = self.url(&format!("manifests/{tag}"))?;
        let answer = self.get(&url, MANIFEST_TYPE, MAX_JSON_BYTES).await?;
        let published = answer
            .headers
            .get("docker-content-digest")
            .and_then(|digest| digest.to_str().ok())
            .and_then(|digest| digest.strip_prefix("sha256:"));
        if published.is_some_and(|digest| !digest.eq_ignore_ascii_case(&sha256_hex(&answer.body))) {
            return Err(Failure::DigestMismatch);
        }

        let manifest: Manifest =
            serde_json::from_slice(&answer.body).map_err(|_| Failure::Unreadable(NOT_A_CHART))?;
        let mut charts = manifest
            .layers
            .iter()
            .filter(|layer| CHART_TYPES.contains(&layer.media_type.as_str()));
        let (Some(layer), None) = (charts.next(), charts.next()) else {
            return Err(Failure::Unreadable(NOT_A_CHART));
        };
        if layer.size > MAX_ARCHIVE_BYTES as u64 {
            return Err(Failure::TooLarge(ARCHIVE_TOO_LARGE));
        }
        let digest = parse_digest(&layer.digest)?;
        let url = self.url(&format!("blobs/sha256:{digest}"))?;
        let blob = self
            .get(&url, "application/octet-stream, */*", MAX_ARCHIVE_BYTES)
            .await?;
        Ok((blob.body, digest))
    }

    fn url(&self, rest: &str) -> Result<Url, Failure> {
        self.source
            .base
            .join(&format!("/v2/{}/{rest}", self.path))
            .map_err(|_| Failure::Unreachable)
    }

    async fn get(
        &mut self,
        url: &Url,
        accept: &'static str,
        max_bytes: usize,
    ) -> Result<Answer, Failure> {
        let mut answer = self.ask(url, accept, max_bytes).await?;
        // Only the registry itself may start a sign-in, not a host it redirects to.
        if answer.status == StatusCode::UNAUTHORIZED && answer.from_asked_origin && !self.signed_in
        {
            self.sign_in(&answer.headers).await?;
            self.signed_in = true;
            answer = self.ask(url, accept, max_bytes).await?;
        }
        answer.success().map_err(|failure| self.explain(failure))
    }

    /// Without its credentials a private registry only says that access is denied.
    fn explain(&self, failure: Failure) -> Failure {
        match &self.withheld_from {
            Some(realm) if failure == Failure::Denied => Failure::SignInElsewhere(realm.clone()),
            _ => failure,
        }
    }

    async fn ask(
        &self,
        url: &Url,
        accept: &'static str,
        max_bytes: usize,
    ) -> Result<Answer, Failure> {
        let too_large = if max_bytes == MAX_ARCHIVE_BYTES {
            ARCHIVE_TOO_LARGE
        } else {
            "The registry's answer is too large."
        };
        self.http
            .get(Ask {
                url: url.clone(),
                accept,
                authorization: self.token.as_ref(),
                max_bytes,
                too_large,
            })
            .await
    }

    /// Follows the registry's challenge. The credentials go to the registry's own origin, or to
    /// another one that the user approved.
    async fn sign_in(&mut self, headers: &HeaderMap) -> Result<(), Failure> {
        let challenges: Vec<Challenge> = headers
            .get_all(WWW_AUTHENTICATE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(Challenge::parse)
            .collect();
        let bearer = challenges.iter().find_map(|challenge| match challenge {
            Challenge::Bearer { realm, service } => Some((realm, service)),
            Challenge::Basic => None,
        });
        let Some((realm, service)) = bearer else {
            if challenges.is_empty() || self.source.authorization.is_none() {
                return Err(Failure::Denied);
            }
            self.token.clone_from(&self.source.authorization);
            return Ok(());
        };

        let mut url = Url::parse(realm).map_err(|_| UNREADABLE)?;
        if url.scheme() != "https" {
            return Err(UNREADABLE);
        }
        url.set_fragment(None);
        // The scope is this chart, whatever the registry asks for.
        let scope = format!("repository:{}:pull", self.path);
        url.query_pairs_mut().append_pair("scope", &scope);
        if let Some(service) = service {
            url.query_pairs_mut().append_pair("service", service);
        }

        let realm = origin(&url);
        let approved = realm == self.source.origin() || self.approved.contains(&realm);
        let authorization = self.source.authorization.as_ref().filter(|_| approved);
        if self.source.authorization.is_some() && !approved {
            self.withheld_from = Some(realm);
        }
        let answer = self
            .http
            .get(Ask {
                url,
                accept: "application/json",
                authorization,
                max_bytes: MAX_TOKEN_BYTES,
                too_large: "The registry's sign-in answer is too large.",
            })
            .await?
            .success()
            .map_err(|failure| self.explain(failure))?;
        let token: Token = serde_json::from_slice(&answer.body).map_err(|_| UNREADABLE)?;
        let token = token.token.or(token.access_token).ok_or(UNREADABLE)?;
        let mut token =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| UNREADABLE)?;
        token.set_sensitive(true);
        self.token = Some(token);
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Challenge {
    Basic,
    Bearer {
        realm: String,
        service: Option<String>,
    },
}

impl Challenge {
    pub(super) fn parse(header: &str) -> Option<Self> {
        let header = header.trim();
        let (scheme, mut rest) = header.split_once(' ').unwrap_or((header, ""));
        if scheme.eq_ignore_ascii_case("basic") {
            return Some(Self::Basic);
        }
        if !scheme.eq_ignore_ascii_case("bearer") {
            return None;
        }
        let mut realm = None;
        let mut service = None;
        while let Some((name, after)) = rest.split_once('=') {
            let (value, after) = match after.strip_prefix('"') {
                Some(quoted) => quoted.split_once('"')?,
                None => after.split_once(',').unwrap_or((after, "")),
            };
            match name.trim().to_ascii_lowercase().as_str() {
                "realm" => realm = Some(value.to_owned()),
                "service" => service = Some(value.to_owned()),
                _ => {}
            }
            rest = after.trim_start_matches([',', ' ']);
        }
        realm.map(|realm| Self::Bearer { realm, service })
    }
}

/// The target of `Link: <...>; rel="next"`.
fn next_page(current: &Url, headers: &HeaderMap) -> Result<Option<Url>, Failure> {
    let Some(link) = headers.get(LINK).and_then(|link| link.to_str().ok()) else {
        return Ok(None);
    };
    let Some((target, relation)) = link.strip_prefix('<').and_then(|link| link.split_once('>'))
    else {
        return Ok(None);
    };
    if !relation.contains("next") {
        return Ok(None);
    }
    current.join(target).map(Some).map_err(|_| UNREADABLE)
}

fn is_tag(tag: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    tag.len() <= 128
        && tag.bytes().next().is_some_and(word)
        && tag
            .bytes()
            .all(|byte| word(byte) || matches!(byte, b'.' | b'-'))
}
