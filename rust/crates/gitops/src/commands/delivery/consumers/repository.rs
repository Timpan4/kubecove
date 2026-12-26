//! Tells whether two objects name the same repository, which people write in several ways.
//!
//! Two addresses are the same repository when they have the same kind and are equal after this:
//!
//! - the scheme goes, so `https://`, `http://`, `ssh://`, `git://` and `git@host:path` compare
//!   equal, and with it that scheme's default port;
//! - the user part goes, because it is a login or a credential;
//! - the host is lower case. A path keeps its case, because some servers tell the difference;
//! - slashes at the end of the path go, and for Git one `.git` before them;
//! - a fragment goes. A query stays part of the comparison, and is never shown.
//!
//! Another port, host alias, mirror or redirect is a different repository. Such a match is always
//! labelled inferred.
use crate::commands::delivery::argo::source::without_password;

/// What the address names. A Git repository and a chart repository at one address differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands) enum RepositoryKind {
    Git,
    /// A Helm repository with an index.
    Helm,
    /// A registry path that holds charts.
    HelmOci,
    /// One artifact in a registry.
    Oci,
    /// An object storage bucket: its endpoint, then its name.
    Bucket,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct Repository {
    pub(super) kind: RepositoryKind,
    address: String,
}

impl Repository {
    /// `None` for an address that names no server or still holds a template expression.
    pub(in crate::commands) fn new(kind: RepositoryKind, url: &str) -> Option<Self> {
        let url = url.trim();
        if url.contains("{{") || url.contains(char::is_whitespace) {
            return None;
        }
        let url = url.split('#').next().unwrap_or_default();
        let (scheme, rest) = match url.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => (String::new(), url),
        };
        let default_port = default_port(kind, &scheme)?;
        let (location, query) = match rest.split_once('?') {
            Some((location, query)) => (location, Some(query)),
            None => (rest, None),
        };
        let location = if scheme.is_empty() {
            without_password(location)
        } else {
            location
        };
        let (authority, path) = if kind == RepositoryKind::Git && scheme.is_empty() {
            // The short form of an SSH address: `git@host:org/repo`.
            location
                .split_once(':')
                .filter(|(host, _)| !host.contains('/'))?
        } else {
            location.split_once('/').unwrap_or((location, ""))
        };
        let host = authority
            .rsplit('@')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let host = host.strip_suffix(default_port).unwrap_or(&host);
        let mut path = path.trim_matches('/');
        if kind == RepositoryKind::Git {
            path = path
                .strip_suffix(".git")
                .unwrap_or(path)
                .trim_end_matches('/');
        }
        // Only a chart repository or a chart registry can be a whole server.
        let whole = matches!(kind, RepositoryKind::Helm | RepositoryKind::HelmOci);
        if host.is_empty() || (path.is_empty() && !whole) {
            return None;
        }
        let mut address = host.to_string();
        if !path.is_empty() {
            address.push('/');
            address.push_str(path);
        }
        if let Some(query) = query.filter(|query| !query.is_empty()) {
            address.push('?');
            address.push_str(query);
        }
        Some(Self { kind, address })
    }

    /// The normalised address without its query, which can hold a token.
    pub(in crate::commands) fn display(&self) -> &str {
        self.address.split('?').next().unwrap_or_default()
    }
}

/// The port that `scheme` implies, or `None` when `kind` cannot use that scheme.
fn default_port(kind: RepositoryKind, scheme: &str) -> Option<&'static str> {
    Some(match (kind, scheme) {
        (RepositoryKind::Git | RepositoryKind::Helm | RepositoryKind::Bucket, "https")
        | (RepositoryKind::HelmOci | RepositoryKind::Oci, "oci" | "") => ":443",
        (RepositoryKind::Git | RepositoryKind::Helm | RepositoryKind::Bucket, "http") => ":80",
        (RepositoryKind::Git, "ssh" | "") => ":22",
        (RepositoryKind::Git, "git") => ":9418",
        (RepositoryKind::Bucket, "") => ":443",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(url: &str) -> Option<Repository> {
        Repository::new(RepositoryKind::Git, url)
    }

    #[test]
    fn spellings_of_one_git_repository_are_equal() {
        for url in [
            "https://github.com/acme/Platform",
            "https://github.com/acme/Platform.git",
            "https://github.com/acme/Platform.git/",
            "https://GitHub.com:443/acme/Platform/",
            "HTTP://github.com:80/acme/Platform",
            "https://me:token@github.com/acme/Platform#main",
            "ssh://git@github.com/acme/Platform.git",
            "ssh://git@github.com:22/acme/Platform",
            "git@github.com:acme/Platform.git",
            "  git@GITHUB.com:/acme/Platform  ",
        ] {
            let found = git(url).unwrap_or_else(|| panic!("{url} names a repository"));
            assert_eq!(found.display(), "github.com/acme/Platform", "{url}");
            assert_eq!(
                Some(found),
                git("https://github.com/acme/Platform"),
                "{url}"
            );
        }
    }

    #[test]
    fn a_doubtful_spelling_is_another_repository() {
        let known = git("https://git.example/acme/platform");
        for url in [
            "https://git.example/Acme/platform",
            "https://git.example:8443/acme/platform",
            "ssh://git@git.example:2222/acme/platform",
            "https://www.git.example/acme/platform",
            "https://git.example/acme/platform.git.git",
            "https://git.example/acme/platform-docs",
            "https://git.example/acme/platform?project=2",
        ] {
            assert!(git(url).is_some(), "{url}");
            assert_ne!(git(url), known, "{url}");
        }
    }

    #[test]
    fn an_address_without_a_server_matches_nothing() {
        for url in [
            "",
            "/srv/git/platform",
            "file:///srv/git/platform",
            "acme/platform",
            "https://git.example/",
            "https:///acme/platform",
            "https://git.example/{{path.basename}}",
        ] {
            assert_eq!(git(url), None, "{url}");
        }
    }

    #[test]
    fn a_query_is_compared_and_never_shown() {
        let one = git("https://git.example/repo?private_token=one").unwrap();
        assert_ne!(
            Some(&one),
            git("https://git.example/repo?private_token=two").as_ref()
        );
        assert_eq!(one.display(), "git.example/repo");
        for url in [
            "git@git.example:repo?token=hunter2",
            "me:hunter2@git.example:repo#hunter2",
            "me:hun@ter2@git.example:repo",
        ] {
            assert_eq!(git(url).unwrap().display(), "git.example/repo", "{url}");
        }
    }

    #[test]
    fn chart_repositories_and_registries_keep_their_kind() {
        let helm = |url| Repository::new(RepositoryKind::Helm, url);
        assert_eq!(
            helm("https://charts.example"),
            helm("http://Charts.example/")
        );
        assert_ne!(helm("https://h.example/a.git"), helm("https://h.example/a"));
        assert_eq!(helm("oci://ghcr.io/acme"), None);
        // Argo CD writes a chart registry without a scheme.
        let oci = |url| Repository::new(RepositoryKind::HelmOci, url);
        assert_eq!(
            oci("oci://ghcr.io/acme/charts"),
            oci("ghcr.io/acme/charts/")
        );
        assert_eq!(
            oci("registry.example.com"),
            oci("oci://Registry.example.com:443/")
        );
        assert!(oci("registry.example.com").is_some());
        assert_eq!(oci(""), None);
        assert_ne!(
            oci("oci://ghcr.io/acme/charts"),
            Repository::new(RepositoryKind::Oci, "oci://ghcr.io/acme/charts")
        );
    }
}
