//! Text from repositories and controllers, made safe to show.
use std::borrow::Cow;

/// Punctuation of the text around a URL, kept when it ends a word whose query is removed.
const CLOSING: &[char] = &['"', '\'', '<', '>', '`', ')', ']', '}', ',', '.', ';', ':'];

/// `text` with the user info and query of every URL in it removed. Either can hold a token. An
/// address without a scheme, such as `git@host:repo?token=...`, is treated the same.
///
/// A quote does not end a URL: a password or token may contain one. Text that follows a URL
/// without a space can therefore be removed with its query, which is safer than showing a secret.
pub(in crate::commands) fn without_credentials(text: &str) -> String {
    safe(text).into_owned()
}

/// [`without_credentials`], without a copy of text that holds no address with any.
pub(super) fn safe(text: &str) -> Cow<'_, str> {
    // Without one of these no address has a user, a query or a fragment.
    if !text.contains(['@', '?', '#']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        without_url_credentials(text)
            .split_inclusive(char::is_whitespace)
            .map(schemeless)
            .collect(),
    )
}

/// `word` without the query, fragment and password of an address that names no scheme.
fn schemeless(word: &str) -> String {
    if word.contains("://") {
        return word.to_string();
    }
    // The password goes first. It can hold `?` or `#`, and cutting there would leave its start.
    let kept = without_user_password(word);
    // Other text can hold `?` or `#` too, such as `issue#12`.
    let extra = kept.find(['?', '#']).filter(|at| {
        let (address, extra) = kept.split_at(*at);
        extra.contains('=') || extra.starts_with('#') && address.contains('@')
    });
    let Some(extra) = extra else {
        return kept;
    };
    let end = kept.trim_end().trim_end_matches(CLOSING).len().max(extra);
    format!("{}{}", &kept[..extra], &kept[end..])
}

fn without_user_password(word: &str) -> String {
    let authority = word.split('/').next().unwrap_or_default();
    let Some((user, host)) = authority.rsplit_once('@') else {
        return word.to_string();
    };
    // `web:1.2@sha256:...` is an image, not a user with a password.
    let digest = host.split_once(':').is_some_and(|(kind, hash)| {
        let hash = hash.trim_end().trim_end_matches(CLOSING);
        matches!(kind, "sha256" | "sha384" | "sha512")
            && !hash.is_empty()
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if digest || !user.contains(':') {
        return word.to_string();
    }
    let quote = word.len()
        - word
            .trim_start_matches(['"', '\'', '`', '<', '(', '[', '{'])
            .len();
    format!("{}{}", &word[..quote], &word[user.len() + 1..])
}

fn without_url_credentials(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("://") {
        let (before, after) = rest.split_at(start + 3);
        result.push_str(before);
        let url = after.split(char::is_whitespace).next().unwrap_or_default();
        let authority = url.split(['/', '?', '#']).next().unwrap_or_default();
        let host = authority.rfind('@').map_or(0, |at| at + 1);
        rest = &after[host..];
        let url = &url[host..];
        let query = url
            .find(['?', '#'])
            // Another URL comes first, so the query belongs to that one.
            .filter(|query| !url[..*query].contains("://"));
        if let Some(query) = query {
            result.push_str(&url[..query]);
            rest = &rest[url.trim_end_matches(CLOSING).len()..];
        }
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::without_credentials;

    #[test]
    fn a_quote_inside_a_url_hides_nothing_from_redaction() {
        for (text, expected) in [
            ("https://user:pa'ss@host/repo", "https://host/repo"),
            ("https://user:pa\"s`s@host/repo", "https://host/repo"),
            (
                "clone 'https://user:pa'ss@host/repo' failed",
                "clone 'https://host/repo' failed",
            ),
            (
                "https://host/it's/repo?token=ab'cd",
                "https://host/it's/repo",
            ),
            ("https://host/repo#ab'cd next", "https://host/repo next"),
            (
                "Get \"https://u:p@h/x?X-Sig=1\": denied, see ssh://git@h:22/r",
                "Get \"https://h/x\": denied, see ssh://h:22/r",
            ),
            (
                "'https://a.example','https://u:p@b.example/r?t=1'.",
                "'https://a.example','https://b.example/r'.",
            ),
            ("https://proxy/https://u:p@h/r", "https://proxy/https://h/r"),
            ("https://host/path@v1", "https://host/path@v1"),
            // Addresses without a scheme.
            (
                "failed to fetch git@h:org/r?token=hunter2",
                "failed to fetch git@h:org/r",
            ),
            (
                "fetch 'h.example/r?access_token=hunter2':\ndenied",
                "fetch 'h.example/r':\ndenied",
            ),
            (
                "clone \"me:hunter2@h:org/r\" failed",
                "clone \"h:org/r\" failed",
            ),
            ("git@h:org/r", "git@h:org/r"),
            ("git@h:org/r#token=hunter2", "git@h:org/r"),
            (
                "fetch 'git@h:org/r#hunter2' failed",
                "fetch 'git@h:org/r' failed",
            ),
            ("see issue#12", "see issue#12"),
            (
                "clone me:hunter2@shared.example:org/r failed",
                "clone shared.example:org/r failed",
            ),
            ("clone me:hunter2@sha256:org/r", "clone sha256:org/r"),
            (
                "clone me:hunter2#a=b@shared.example:org/r",
                "clone shared.example:org/r",
            ),
            ("clone me:hun?ter=2@h:org/r?t=1", "clone h:org/r"),
            ("image 'web:1.2@sha256:ab'.", "image 'web:1.2@sha256:ab'."),
            ("web:1.2@sha256:ab is ready?", "web:1.2@sha256:ab is ready?"),
            ("reg:5000/web:1@sha256:ab", "reg:5000/web:1@sha256:ab"),
        ] {
            assert_eq!(without_credentials(text), expected, "{text}");
        }
    }
}
