//! The order of chart versions, by the precedence rules of Semantic Versioning.
use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Version {
    numbers: [u64; 3],
    pre_release: Vec<Identifier>,
}

/// A number sorts before text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

impl Version {
    /// Like Helm it takes a leading `v` and fewer than three numbers. Build metadata has no order.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split_once('+').map_or(text, |(version, _)| version);
        let (core, pre_release) = match text.split_once('-') {
            Some((core, pre_release)) => (core, Some(pre_release)),
            None => (text, None),
        };
        let mut numbers = [0; 3];
        let mut parts = core.split('.');
        for (index, number) in numbers.iter_mut().enumerate() {
            match parts.next() {
                Some(part) => *number = parse_number(part)?,
                None if index > 0 => break,
                None => return None,
            }
        }
        if parts.next().is_some() {
            return None;
        }
        let pre_release = pre_release.map_or_else(
            || Some(Vec::new()),
            |text| text.split('.').map(Identifier::parse).collect(),
        )?;
        Some(Self {
            numbers,
            pre_release,
        })
    }

    pub(super) fn is_pre_release(&self) -> bool {
        !self.pre_release.is_empty()
    }
}

impl Identifier {
    fn parse(text: &str) -> Option<Self> {
        let valid = !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        valid.then(|| parse_number(text).map_or_else(|| Self::Text(text.to_owned()), Self::Number))
    }
}

fn parse_number(text: &str) -> Option<u64> {
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers
            .cmp(&other.numbers)
            // A pre-release comes before its release.
            .then_with(|| other.is_pre_release().cmp(&self.is_pre_release()))
            .then_with(|| self.pre_release.cmp(&other.pre_release))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
