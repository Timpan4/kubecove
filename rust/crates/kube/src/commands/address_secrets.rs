//! Hides the parts of an address that can hold a token before a `GitOps` object or an error about it
//! leaves the backend: the user, the query, and the path of a webhook.
use super::flux_catalog::notification_text;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Reads as a placeholder in a draft, so it can never be written to a cluster.
pub const HIDDEN: &str = "<hidden value>";
/// The value is not in the object before the change.
pub const NEW_HIDDEN: &str = "<new hidden value>";

const NOTIFICATION_GROUP: &str = "notification.toolkit.fluxcd.io";
/// Provider types whose address names a repository. Their token is in a Secret.
const REPOSITORY_PROVIDERS: &[&str] = &[
    "azuredevops",
    "bitbucket",
    "bitbucketserver",
    "gitea",
    "giteapullrequestcomment",
    "github",
    "githubdispatch",
    "githubpullrequestcomment",
    "gitlab",
    "gitlabmergerequestcomment",
];
/// Query keys that select content. Every other query is hidden.
const PLAIN_KEYS: &[&str] = &[
    "branch",
    "depth",
    "ref",
    "revision",
    "sslmode",
    "submodules",
    "tag",
    "timeout",
    "version",
];

/// Whether objects of this API are definitions whose addresses are hidden.
pub(crate) fn applies(api_version: &str) -> bool {
    let group = api_version.split_once('/').map_or("", |(group, _)| group);
    group == "argoproj.io" || group.ends_with(".fluxcd.io")
}

/// Hides token material in every text of a `GitOps` object. With `before`, a hidden value that is not
/// in there is marked as new, so that a change of it still shows.
pub fn hide_addresses(kind: &str, value: &mut Value, before: Option<&Value>) {
    let mut hider = Hider::default();
    if let Some(before) = before {
        hider.object(kind, &mut before.clone());
        hider.known = Some(std::mem::take(&mut hider.found));
    }
    hider.object(kind, value);
}

/// Hides token material in a message about one object, which can quote its fields.
pub fn hide_in_error(api_version: &str, kind: &str, message: String) -> String {
    if !applies(api_version) {
        return message;
    }
    if let Some((NOTIFICATION_GROUP, _)) = api_version.split_once('/') {
        return notification_text(NOTIFICATION_GROUP, kind, message);
    }
    Hider::default().text(&message, false)
}

#[derive(Default)]
struct Hider {
    known: Option<BTreeSet<String>>,
    found: BTreeSet<String>,
}

impl Hider {
    fn object(&mut self, kind: &str, value: &mut Value) {
        let address = (kind == "Provider")
            .then(|| self.provider_address(value))
            .flatten();
        self.walk(value);
        if let Some(address) = address
            && let Some(field) = value.pointer_mut("/spec/address")
        {
            *field = json!(address);
        }
    }

    fn walk(&mut self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.text(text, false),
            Value::Array(items) => {
                for item in items {
                    self.walk(item);
                }
            }
            Value::Object(fields) => {
                for item in fields.values_mut() {
                    self.walk(item);
                }
            }
            _ => {}
        }
    }

    /// A chat webhook has its token in the path, and a queue has it in a connection string.
    fn provider_address(&mut self, provider: &Value) -> Option<String> {
        let text = |field: &str| provider.pointer(field).and_then(Value::as_str);
        let address = text("/spec/address")?;
        let kind = text("/spec/type").unwrap_or_default();
        let is_url = address.split_once("://").is_some_and(|(scheme, _)| {
            !scheme.is_empty() && scheme.chars().all(is_scheme) && !address.contains(is_space)
        });
        Some(if is_url {
            self.text(address, !REPOSITORY_PROVIDERS.contains(&kind))
        } else if address.is_empty() || kind == "googlepubsub" {
            address.to_owned()
        } else {
            self.mark(address).to_owned()
        })
    }

    fn mark(&mut self, part: &str) -> &'static str {
        let new = self
            .known
            .as_ref()
            .is_some_and(|known| !known.contains(part));
        self.found.insert(part.to_owned());
        if new { NEW_HIDDEN } else { HIDDEN }
    }

    /// `webhook` hides the whole path of every address.
    fn text(&mut self, text: &str, webhook: bool) -> String {
        let mut shown = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find("://") {
            let (before, after) = rest.split_at(at + 3);
            self.without_scheme(before, &mut shown);
            let mut end = after.find(is_space).unwrap_or(after.len());
            // Another address can follow without a space.
            if let Some(next) = after[..end].find("://") {
                end = after[..next].trim_end_matches(is_scheme).len();
            }
            self.address(&after[..end], webhook, &mut shown);
            rest = &after[end..];
        }
        self.without_scheme(rest, &mut shown);
        shown
    }

    /// Text around addresses, where `user:password@host:path` can stand.
    fn without_scheme(&mut self, text: &str, shown: &mut String) {
        for word in text.split_inclusive(is_space) {
            let authority = word.split('/').next().unwrap_or_default();
            let credentials = authority.rsplit_once('@').filter(|(user, host)| {
                // `web:1.2@sha256:...` is an image.
                user.contains(':') && !host.starts_with("sha256:") && !host.starts_with("sha512:")
            });
            if let Some((user, _)) = credentials {
                shown.push_str(self.mark(user));
                shown.push_str(&word[user.len()..]);
            } else {
                shown.push_str(word);
            }
        }
    }

    /// Everything of one address after its scheme.
    fn address(&mut self, address: &str, webhook: bool, shown: &mut String) {
        let end = address.find(['/', '?', '#']).unwrap_or(address.len());
        let (authority, rest) = address.split_at(end);
        let (user, host) = authority.rsplit_once('@').unwrap_or(("", authority));
        if !user.is_empty() {
            // `shown` ends with the scheme.
            let plain = is_plain_user(shown, user);
            shown.push_str(if plain { user } else { self.mark(user) });
            shown.push('@');
        }
        shown.push_str(host);
        if (webhook || is_webhook(host, rest)) && !rest.trim_matches('/').is_empty() {
            shown.push('/');
            shown.push_str(self.mark(rest));
            return;
        }
        let (path, query) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
        shown.push_str(path);
        if is_plain(query) {
            shown.push_str(query);
        } else {
            shown.push_str(&query[..1]);
            shown.push_str(self.mark(query));
        }
    }
}

/// Whether the user of an address is no secret: `git`, or any SSH user without a password. SSH signs
/// in with a key. `scheme` ends with the scheme of the address and its `://`.
pub fn is_plain_user(scheme: &str, user: &str) -> bool {
    let scheme = scheme.trim_end_matches("://");
    let name = scheme
        .rsplit(|character: char| !is_scheme(character))
        .next();
    let ssh = name.is_some_and(|name| name.eq_ignore_ascii_case("ssh"));
    user == "git" || ssh && !user.contains(':') && !user.to_ascii_lowercase().contains("%3a")
}

fn is_space(character: char) -> bool {
    character.is_whitespace()
}

fn is_scheme(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
}

fn is_webhook(host: &str, path: &str) -> bool {
    let named = |name: &str| {
        let name = name.to_ascii_lowercase();
        matches!(name.as_str(), "hook" | "hooks" | "webhook" | "webhooks")
    };
    // What follows such a segment is the secret part, so the last one hides nothing.
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let before_last = segments.split_last().map_or(&[][..], |(_, before)| before);
    host.split('.').any(named) || before_last.iter().any(|segment| named(segment))
}

/// Whether a query or fragment, with its first character, only selects content.
pub fn is_plain(query: &str) -> bool {
    if let Some(fragment) = query.strip_prefix('#') {
        return !fragment.contains('=');
    }
    let query = query.trim_start_matches('?');
    query.is_empty()
        || query.split(['&', '#']).all(|part| {
            part.split_once('=')
                .is_some_and(|(key, _)| PLAIN_KEYS.contains(&key))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLUX: &str = "notification.toolkit.fluxcd.io/v1beta3";

    #[test]
    fn hides_the_user_query_and_webhook_path_of_an_address() {
        for (text, expected) in [
            ("https://me:hunter2@h/r", "https://<hidden value>@h/r"),
            ("https://hunter2@h/r", "https://<hidden value>@h/r"),
            ("https://git:hunter2@h/r", "https://<hidden value>@h/r"),
            ("https://h/r?token=hunter2", "https://h/r?<hidden value>"),
            ("https://h?ref=a&sig=hunter2", "https://h?<hidden value>"),
            ("https://h/r#t=hunter2", "https://h/r#<hidden value>"),
            (
                "https://hooks.slack.com/services/T/hunter2",
                "https://hooks.slack.com/<hidden value>",
            ),
            (
                "https://discord.com/api/webhooks/1/hunter2",
                "https://discord.com/<hidden value>",
            ),
            (
                "see https://a.example/x,https://u:hunter2@b.example/r now",
                "see https://a.example/x,https://<hidden value>@b.example/r now",
            ),
            ("me:hunter2@h:org/r", "<hidden value>@h:org/r"),
            ("ssh://me:hunter2@h/r", "ssh://<hidden value>@h/r"),
            ("ssh://me%3Ahunter2@h/r", "ssh://<hidden value>@h/r"),
            // Nothing here can sign anybody in.
            ("ssh://APKA123@h/v1/repos/r", "ssh://APKA123@h/v1/repos/r"),
            ("ssh://git@h/org/r", "ssh://git@h/org/r"),
            ("git@h:org/r", "git@h:org/r"),
            ("https://h/r//deploy?ref=v1", "https://h/r//deploy?ref=v1"),
            ("https://h/docs#setup", "https://h/docs#setup"),
            (
                "https://github.com/org/hooks",
                "https://github.com/org/hooks",
            ),
            ("reg:5000/web:1@sha256:ab", "reg:5000/web:1@sha256:ab"),
            ("web:1.2@sha256:ab", "web:1.2@sha256:ab"),
            ("Is it ready? Yes.", "Is it ready? Yes."),
        ] {
            assert_eq!(Hider::default().text(text, false), expected, "{text}");
        }
    }

    #[test]
    fn a_provider_address_shows_its_server_and_a_repository() {
        for (kind, address, expected) in [
            (
                "msteams",
                "https://flows.example.com/run/hunter2",
                "https://flows.example.com/<hidden value>",
            ),
            (
                "azureeventhub",
                "Endpoint=sb://bus/;SharedAccessKey=hunter2",
                "<hidden value>",
            ),
            (
                "github",
                "https://github.com/org/shop",
                "https://github.com/org/shop",
            ),
            (
                "gitlab",
                "https://me:hunter2@gitlab.com/org/shop",
                "https://<hidden value>@gitlab.com/org/shop",
            ),
            ("nats", "nats://bus:4222", "nats://bus:4222"),
            ("googlepubsub", "my-project", "my-project"),
        ] {
            let mut provider = json!({ "spec": { "type": kind, "address": address } });
            hide_addresses("Provider", &mut provider, None);
            assert_eq!(provider["spec"]["address"], expected, "{kind}");
        }
    }

    #[test]
    fn only_a_value_that_was_not_there_before_reads_as_new() {
        let provider = |token: &str, name: &str| {
            json!({ "spec": {
                "type": "slack", "username": name,
                "address": format!("https://hooks.slack.com/services/{token}"),
            } })
        };
        let before = provider("hunter2", "a");
        for (token, shown) in [
            ("hunter2", "https://hooks.slack.com/<hidden value>"),
            ("hunter3", "https://hooks.slack.com/<new hidden value>"),
        ] {
            let mut after = provider(token, "b");
            hide_addresses("Provider", &mut after, Some(&before));
            assert_eq!(after["spec"]["address"], shown);
            assert_eq!(after["spec"]["username"], "b");
        }
    }

    #[test]
    fn an_error_that_quotes_a_field_keeps_its_reason() {
        let quoted =
            |address: &str| format!("spec.address: Invalid value: \"{address}\": too long");
        let shown = hide_in_error(
            FLUX,
            "Provider",
            quoted("https://chat.example.com/x/hunter2"),
        );
        assert!(
            !shown.contains("hunter2") && shown.ends_with("too long"),
            "{shown}"
        );
        let source = "source.toolkit.fluxcd.io/v1";
        let shown = hide_in_error(source, "Bucket", quoted("https://h/b?sig=hunter2"));
        assert!(
            !shown.contains("hunter2") && shown.ends_with("too long"),
            "{shown}"
        );
        let other = quoted("https://h/b?sig=1");
        assert_eq!(hide_in_error("apps/v1", "Deployment", other.clone()), other);
    }
}
