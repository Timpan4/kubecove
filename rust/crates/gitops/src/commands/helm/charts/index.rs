//! The `index.yaml` of a chart repository.
use super::failure::Failure;
use super::http::{Ask, Http};
use super::source::Source;
use super::version::Version;
use crate::commands::helpers::{YamlBudget, YamlReadError, check_yaml};
use crate::models::{HelmChartSearchResult, HelmChartSummary, HelmChartVersion};
use serde::Deserialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use tokio::sync::Semaphore;

const MAX_INDEX_BYTES: usize = 24 * 1024 * 1024;
const INDEX_TOO_LARGE: &str = "The chart index is larger than 24 MiB.";
/// The parser keeps an event of about 150 bytes for each node before it reads the first field.
const MAX_YAML_MARKS: usize = 2_000_000;
/// More than an index of the size above needs without aliases, which repeat what they name.
const MAX_EXPANDED: usize = 160 * 1024 * 1024;
const MAX_RESULTS: usize = 200;
const MAX_VERSIONS: usize = 1_000;
const MAX_VERSION_LENGTH: usize = 128;
const MAX_DESCRIPTION: usize = 500;
const UNREADABLE: Failure = Failure::Unreadable("Its index.yaml is not a chart index.");

/// One index at a time for the whole process, so that many sessions cannot add up their memory.
static PARSING: Semaphore = Semaphore::const_new(1);

/// The versions of each chart, newest first. No chart has an empty list.
pub(super) struct Index {
    charts: BTreeMap<String, Vec<Release>>,
}

pub(super) struct Release {
    pub(super) version: String,
    app_version: Option<String>,
    description: Option<String>,
    created: Option<String>,
    deprecated: bool,
    pub(super) digest: Option<String>,
    pub(super) url: Option<String>,
}

#[derive(Deserialize)]
struct IndexFile {
    entries: BTreeMap<String, Option<Vec<Entry>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    version: Option<String>,
    app_version: Option<String>,
    description: Option<String>,
    created: Option<String>,
    deprecated: Option<bool>,
    digest: Option<String>,
    urls: Option<Vec<String>>,
}

impl Index {
    pub(super) async fn fetch(http: &Http, source: &Source) -> Result<Self, Failure> {
        let url = source
            .base
            .join("index.yaml")
            .map_err(|_| Failure::Unreachable)?;
        let answer = http
            .get(Ask {
                url,
                accept: "application/yaml, text/yaml, */*;q=0.5",
                authorization: source.authorization.as_ref(),
                max_bytes: MAX_INDEX_BYTES,
                too_large: INDEX_TOO_LARGE,
            })
            .await?
            .success()?;
        let turn = PARSING.acquire().await.map_err(|_| UNREADABLE)?;
        tokio::task::spawn_blocking(move || {
            // Held until the work ends, also when the user leaves before that.
            let _turn = turn;
            Self::parse(&answer.body)
        })
        .await
        .map_err(|_| UNREADABLE)?
    }

    pub(super) fn parse(bytes: &[u8]) -> Result<Self, Failure> {
        if yaml_marks(bytes) > MAX_YAML_MARKS {
            return Err(Failure::TooLarge("The chart index has too many entries."));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| UNREADABLE)?;
        check_yaml(text, &mut YamlBudget::new(MAX_EXPANDED)).map_err(|error| match error {
            YamlReadError::TooLarge => Failure::TooLarge("The chart index has too many entries."),
            YamlReadError::Invalid(_) => UNREADABLE,
        })?;
        let file: IndexFile = serde_yaml::from_str(text).map_err(|_| UNREADABLE)?;
        let charts = file
            .entries
            .into_iter()
            .filter(|(name, _)| is_name(name))
            .filter_map(|(name, entries)| {
                let mut releases: Vec<Release> = entries
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(Release::from_entry)
                    .collect();
                releases.sort_by_cached_key(|release| Reverse(Version::parse(&release.version)));
                (!releases.is_empty()).then_some((name, releases))
            })
            .collect();
        Ok(Self { charts })
    }

    pub(super) fn search(&self, query: &str) -> HelmChartSearchResult {
        let query = query.trim().to_lowercase();
        let mut charts = Vec::new();
        let mut total = 0;
        for (name, releases) in &self.charts {
            let Some(latest) = latest(releases) else {
                continue;
            };
            let described = latest.description.as_deref().unwrap_or_default();
            if !name.to_lowercase().contains(&query) && !described.to_lowercase().contains(&query) {
                continue;
            }
            total += 1;
            if charts.len() < MAX_RESULTS {
                charts.push(HelmChartSummary {
                    name: name.clone(),
                    latest_version: latest.version.clone(),
                    app_version: latest.app_version.clone(),
                    description: latest.description.clone(),
                    deprecated: latest.deprecated,
                });
            }
        }
        HelmChartSearchResult { charts, total }
    }

    /// `None` when the index does not have the chart.
    pub(super) fn versions(&self, chart: &str) -> Option<Vec<HelmChartVersion>> {
        let releases = self.charts.get(chart)?;
        Some(
            releases
                .iter()
                .take(MAX_VERSIONS)
                .map(|release| HelmChartVersion {
                    version: release.version.clone(),
                    app_version: release.app_version.clone(),
                    created_at: release.created.clone(),
                    deprecated: release.deprecated,
                })
                .collect(),
        )
    }

    pub(super) fn release(&self, chart: &str, version: &str) -> Option<&Release> {
        self.charts
            .get(chart)?
            .iter()
            .find(|release| release.version == version)
    }
}

impl Release {
    fn from_entry(entry: Entry) -> Option<Self> {
        Some(Self {
            version: entry.version.filter(|version| is_version(version))?,
            app_version: entry
                .app_version
                .map(|text| clean(&text, MAX_VERSION_LENGTH)),
            description: entry.description.map(|text| clean(&text, MAX_DESCRIPTION)),
            created: entry.created.map(|text| clean(&text, MAX_VERSION_LENGTH)),
            deprecated: entry.deprecated.unwrap_or_default(),
            digest: entry.digest.filter(|digest| !digest.is_empty()),
            url: entry.urls.unwrap_or_default().into_iter().next(),
        })
    }
}

/// The newest stable release, or the newest one when all are pre-releases.
fn latest(releases: &[Release]) -> Option<&Release> {
    releases
        .iter()
        .find(|release| {
            Version::parse(&release.version).is_some_and(|version| !version.is_pre_release())
        })
        .or_else(|| releases.first())
}

pub(super) fn is_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 250 && !name.contains(char::is_control)
}

pub(super) fn is_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= MAX_VERSION_LENGTH
        && !version.contains(|c: char| c.is_control() || c.is_whitespace())
}

fn clean(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect()
}

/// Every YAML node follows one of these, so this is an upper bound without a parser.
fn yaml_marks(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .enumerate()
        .filter(|(index, byte)| match byte {
            b'\n' | b'\r' | b',' | b'[' | b'{' | b':' => true,
            // Only an indicator when a blank follows. Most dashes are inside a word.
            b'-' | b'?' => bytes.get(index + 1).is_none_or(u8::is_ascii_whitespace),
            _ => false,
        })
        .count()
}
