//! Turns what a form holds into a change. Rust checks the values again before the review.

use super::Action;
use kubecove_lib::models::{
    ArgoProjectDestination, ArgoProjectSettings, GitOpsAdminChange, GitOpsCredentialReference,
};

/// The values of an open form, as typed.
#[derive(Default)]
pub(super) struct Input {
    pub name: String,
    pub address: String,
    pub repository_type: &'static str,
    pub credential: Option<GitOpsCredentialReference>,
    /// The user chose to register a public repository.
    pub no_credential: bool,
    pub description: String,
    pub repositories: String,
    pub destinations: String,
    pub orphan_warnings: Option<bool>,
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty())
}

/// `<cluster URL or name> <namespace>`, the form a project's destinations are edited in.
pub(super) fn destination_line(destination: &ArgoProjectDestination) -> String {
    let cluster = destination
        .server
        .as_deref()
        .or(destination.name.as_deref())
        .unwrap_or("*");
    format!("{cluster} {}", destination.namespace)
}

/// An unchanged line keeps the destination it came from, also when that one sets both a server and
/// a name.
fn destinations(
    text: &str,
    current: &[ArgoProjectDestination],
) -> Result<Vec<ArgoProjectDestination>, String> {
    lines(text)
        .map(|line| {
            if let Some(kept) = current.iter().find(|kept| destination_line(kept) == line) {
                return Ok(kept.clone());
            }
            // A cluster name can hold spaces. A namespace cannot.
            let Some((cluster, namespace)) = line.rsplit_once(char::is_whitespace) else {
                return Err("Write each destination as a cluster and a namespace.".to_owned());
            };
            let cluster = cluster.trim_end();
            let address = cluster.contains("://") || cluster == "*";
            Ok(ArgoProjectDestination {
                server: address.then(|| cluster.to_owned()),
                name: (!address).then(|| cluster.to_owned()),
                namespace: namespace.to_owned(),
            })
        })
        .collect()
}

fn name(input: &Input) -> Result<String, String> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err("Enter a name.".to_owned());
    }
    Ok(name.to_owned())
}

/// A credential in the URL would show like any other text. `ssh://git@host` holds none.
fn holds_credential(url: &str) -> bool {
    let (scheme, rest) = url.split_once("://").unwrap_or_default();
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let user = authority.rsplit_once('@').map_or("", |(user, _)| user);
    url.contains('?')
        || user.contains(':')
        || (!user.is_empty() && !scheme.eq_ignore_ascii_case("ssh"))
}

fn address(input: &Input) -> Result<String, String> {
    let url = input.address.trim();
    if url.is_empty() {
        return Err("Enter a URL.".to_owned());
    }
    if holds_credential(url) {
        return Err("Remove the user name, password and query from the URL. Pick a credential Secret instead.".to_owned());
    }
    Ok(url.to_owned())
}

fn settings(
    input: &Input,
    current: &[ArgoProjectDestination],
) -> Result<ArgoProjectSettings, String> {
    let description = input.description.trim();
    Ok(ArgoProjectSettings {
        description: (!description.is_empty()).then(|| description.to_owned()),
        source_repos: lines(&input.repositories).map(str::to_owned).collect(),
        destinations: destinations(&input.destinations, current)?,
        orphan_warnings: input.orphan_warnings,
    })
}

pub(super) fn change(action: &Action, input: &Input) -> Result<GitOpsAdminChange, String> {
    let secret = || {
        input
            .credential
            .clone()
            .ok_or_else(|| "Choose the Secret that holds the credential.".to_owned())
    };
    Ok(match action {
        Action::RegisterRepository => GitOpsAdminChange::RegisterRepository {
            name: name(input)?,
            url: address(input)?,
            repository_type: input.repository_type.to_owned(),
            // A Secret that has left the list is not the same as wanting none.
            credential: if input.no_credential {
                None
            } else {
                Some(secret()?)
            },
        },
        Action::RegisterDestination => GitOpsAdminChange::RegisterDestination {
            name: name(input)?,
            server: address(input)?,
            credential: secret()?,
        },
        Action::CreateProject => GitOpsAdminChange::CreateProject {
            name: name(input)?,
            settings: settings(input, &[])?,
        },
        Action::EditProject(project, target) => GitOpsAdminChange::EditProject {
            target: target.clone(),
            resource_version: project.resource_version.clone(),
            settings: settings(input, &project.destinations)?,
        },
        Action::RotateRepository(target) => GitOpsAdminChange::RotateRepositoryCredential {
            target: target.clone(),
            credential: secret()?,
        },
        Action::RotateDestination(target) => GitOpsAdminChange::RotateDestinationCredential {
            target: target.clone(),
            credential: secret()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_lib::models::GitOpsAdminTarget;

    fn on(server: Option<&str>, name: Option<&str>, namespace: &str) -> ArgoProjectDestination {
        ArgoProjectDestination {
            server: server.map(str::to_owned),
            name: name.map(str::to_owned),
            namespace: namespace.into(),
        }
    }

    #[test]
    fn a_project_edit_keeps_untouched_destinations_and_reads_new_ones() {
        let both = on(Some("https://edge.example.test"), Some("edge"), "team-a");
        let text = format!(
            "{}\n\n edge team-b \n* kube-system\n",
            destination_line(&both)
        );
        assert_eq!(
            destinations(&text, std::slice::from_ref(&both)).unwrap(),
            [
                both,
                on(None, Some("edge"), "team-b"),
                on(Some("*"), None, "kube-system"),
            ]
        );
    }

    #[test]
    fn a_destination_without_a_namespace_is_refused() {
        assert!(destinations("https://edge.example.test", &[]).is_err());
    }

    #[test]
    fn a_url_with_a_credential_is_refused_and_an_ssh_user_is_not() {
        for url in [
            "https://robot:hunter2@charts.example.test/shared",
            "https://token@charts.example.test",
            "ssh://git:hunter2@git.example.test/a.git",
            "https://charts.example.test/shared?token=hunter2",
        ] {
            assert!(holds_credential(url), "{url}");
        }
        for url in [
            "https://charts.example.test/@scope/shared",
            "ssh://git@git.example.test/a.git",
            "git@git.example.test:team/a.git",
        ] {
            assert!(!holds_credential(url), "{url}");
        }
    }

    #[test]
    fn only_a_repository_said_to_be_public_needs_no_secret() {
        let input = || Input {
            name: "edge".into(),
            address: "https://edge.example.test".into(),
            repository_type: "git",
            ..Default::default()
        };
        let target = GitOpsAdminTarget {
            name: "cluster-edge".into(),
            uid: "uid-1".into(),
        };
        assert!(change(&Action::RegisterDestination, &input()).is_err());
        assert!(change(&Action::RotateDestination(target), &input()).is_err());
        assert!(change(&Action::RegisterRepository, &input()).is_err());
        let public = Input {
            no_credential: true,
            ..input()
        };
        assert!(change(&Action::RegisterRepository, &public).is_ok());
    }
}
