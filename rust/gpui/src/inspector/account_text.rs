//! Account text for My Account, Users and the refusal notice (ADR 0056). It mirrors
//! `src/lib/account-text.ts`, and the shared parity scenarios hold both clients to it.
use kubecove_lib::models::{
    AccessRoute, IgnoredGroupReason, KubecoveUserState, MyAccount, ReadOnlyCap,
};

pub(super) const GROUPS_OVERAGE: &str = "Your identity provider left out your groups because you have too many. Roles bound to those groups may not apply.";
pub(super) const NO_VISIBLE_ACCESS_TITLE: &str = "No visible access";
pub(super) const NO_VISIBLE_ACCESS: &str = "You are signed in, but Kubernetes shows nothing you can read. Ask an admin to bind a role to your username or one of your groups. This check cannot see access limited to other namespaces.";
pub(super) const USERS_FORBIDDEN: &str = "Your Kubernetes RBAC does not allow you to list users.kubecove.io, so you cannot manage users here.";
pub(super) const NAME_MISMATCH: &str =
    "This object's name does not match its issuer and subject, so KubeCove ignores it.";
pub(super) const NOT_SIGNED_IN_YET: &str = "Never signed in";
pub(super) const NO_USER_OBJECT_YET: &str = "No user object yet";
pub(super) const SIGN_OUT_EVERYWHERE_TITLE: &str = "Sign out everywhere?";
pub(super) const SIGN_OUT_EVERYWHERE_MESSAGE: &str = "This ends all your KubeCove sessions on this server, including this one. You then sign in again.";
pub(super) const SIGN_OUT_EVERYWHERE_CONFIRM: &str = "Sign out of all sessions";
pub(super) const GROUPS_HINT: &str = "One group per line, such as kubecove:viewers.";

/// The route's sentence under My Account's title.
pub(super) fn route_text(route: AccessRoute) -> &'static str {
    match route {
        AccessRoute::Local => "KubeCove uses this computer's kubeconfig. Nobody is signed in.",
        AccessRoute::SharedAccount => {
            "Everyone who can open this server uses the same Kubernetes account."
        }
        AccessRoute::ForwardedToken => "Kubernetes checks your ID token on every request.",
        AccessRoute::Impersonation => {
            "The server acts as you. Your Kubernetes RBAC decides what you can do."
        }
    }
}

/// The user's state, as the Users list badges it.
pub(super) fn user_state_text(state: KubecoveUserState) -> &'static str {
    match state {
        KubecoveUserState::Waiting => "Waiting",
        KubecoveUserState::Active => "Active",
        KubecoveUserState::Blocked => "Blocked",
    }
}

/// `display name || subject`, as `personLabel` does.
pub(super) fn person_label(display_name: Option<&str>, subject: &str) -> String {
    display_name
        .filter(|name| !name.is_empty())
        .unwrap_or(subject)
        .to_owned()
}

/// The title of My Account: the person, or what the route is when nobody is signed in.
pub(super) fn account_title(account: &MyAccount) -> String {
    if let Some(user) = &account.user {
        return person_label(user.display_name.as_deref(), &user.subject);
    }
    match account.route {
        AccessRoute::Local => "This computer".to_owned(),
        _ => "Shared Kubernetes account".to_owned(),
    }
}

/// One ignored group, with the reason it was not sent to Kubernetes.
pub(super) fn ignored_group_text(name: &str, reason: IgnoredGroupReason) -> String {
    let name = if name.is_empty() { "(empty)" } else { name };
    let reason = match reason {
        IgnoredGroupReason::InvalidName => "not a valid group name",
        IgnoredGroupReason::ReservedName => {
            "names that start with system: or kubecove: are reserved"
        }
        IgnoredGroupReason::NotAllowed => "not on this deployment's group allowlist",
    };
    format!("{name}: {reason}")
}

/// What a read-only deployment still allows, as the account names it.
pub(super) fn read_only_text(cap: &ReadOnlyCap) -> String {
    let mut allowed = Vec::new();
    if cap.secrets {
        allowed.push("reading Secrets".to_owned());
    }
    if cap.exec {
        allowed.push("terminals and port forwards".to_owned());
    }
    if cap.user_management {
        allowed.push("managing users".to_owned());
    }
    if !cap.write_namespaces.is_empty() {
        allowed.push(format!("changes in {}", cap.write_namespaces.join(", ")));
    }
    let mut text =
        "This KubeCove deployment is read-only, whatever your Kubernetes RBAC allows.".to_owned();
    if !allowed.is_empty() {
        text.push_str(&format!(" Exceptions: {}.", allowed.join(", ")));
    }
    text
}

/// The kinds of change a Users row can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChangeKind {
    Create,
    SetGroups,
    Block,
    Unblock,
    SignOutEverywhere,
}

/// What the confirmation dialog says before a change is sent.
pub(super) struct ChangeReview {
    pub(super) title: String,
    pub(super) message: &'static str,
    pub(super) confirm: &'static str,
}

/// `reviewChange`: the dialog's title, message and confirm label for `label`. `is_self` is
/// whether the change ends the admin's own session.
pub(super) fn review_change(label: &str, kind: ChangeKind, is_self: bool) -> ChangeReview {
    match kind {
        ChangeKind::SetGroups if is_self => ChangeReview {
            title: format!("Edit groups for {label}"),
            message: "Kubernetes gives you every role bound to these groups. Your open sessions end, including this one, so the change applies at once.",
            confirm: "Save groups",
        },
        ChangeKind::SignOutEverywhere if is_self => ChangeReview {
            title: SIGN_OUT_EVERYWHERE_TITLE.to_owned(),
            message: SIGN_OUT_EVERYWHERE_MESSAGE,
            confirm: SIGN_OUT_EVERYWHERE_CONFIRM,
        },
        ChangeKind::Create => ChangeReview {
            title: format!("Create a user for {label}?"),
            message: "They can open a session once their own groups, or groups you assign, give them access.",
            confirm: "Create user",
        },
        ChangeKind::SetGroups => ChangeReview {
            title: format!("Edit groups for {label}"),
            message: "Kubernetes gives them every role bound to these groups. Their open sessions end so the change applies at once.",
            confirm: "Save groups",
        },
        ChangeKind::Block => ChangeReview {
            title: format!("Block {label}?"),
            message: "Their sessions, live streams and terminals end now, and they cannot open a session until you unblock them.",
            confirm: "Block user",
        },
        ChangeKind::Unblock => ChangeReview {
            title: format!("Unblock {label}?"),
            message: "They can open a session again with their current access.",
            confirm: "Unblock user",
        },
        ChangeKind::SignOutEverywhere => ChangeReview {
            title: format!("Sign {label} out everywhere?"),
            message: "Every sign-in they made before now ends. They can sign in again.",
            confirm: "Sign out user",
        },
    }
}

/// The groups in an edited list, one per line. Blank lines go and repeats count once.
pub(super) fn parse_groups(text: &str) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for line in text.split('\n').filter(|line| !line.is_empty()) {
        if !groups.iter().any(|group| group == line) {
            groups.push(line.to_owned());
        }
    }
    groups
}

/// A group is `kubecove:` followed by printable ASCII that starts and ends without a space.
fn is_kubecove_group(group: &str) -> bool {
    let Some(rest) = group.strip_prefix("kubecove:") else {
        return false;
    };
    let printable = rest.bytes().all(|byte| (0x20..=0x7e).contains(&byte));
    let visible = |byte: Option<u8>| byte.is_some_and(|byte| (0x21..=0x7e).contains(&byte));
    printable && visible(rest.bytes().next()) && visible(rest.bytes().last())
}

/// Why an edited list cannot be saved. The server and the `User` CRD check it again.
pub(super) fn groups_problem(groups: &[String]) -> Option<String> {
    if groups.len() > 16 {
        return Some("Add at most 16 groups.".to_owned());
    }
    if groups.iter().any(|group| group.len() > 256) {
        return Some(
            "Use at most 256 characters per group name, including the kubecove: prefix.".to_owned(),
        );
    }
    groups
        .iter()
        .find(|group| !is_kubecove_group(group))
        .map(|invalid| {
            format!(
                "\"{invalid}\" is not a KubeCove group. Names start with kubecove: and use printable ASCII."
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_split_without_blank_lines_or_repeats() {
        let groups = parse_groups("kubecove:a\n\nkubecove:b\nkubecove:a");
        assert_eq!(groups, ["kubecove:a", "kubecove:b"]);
    }

    #[test]
    fn group_limits_apply_to_distinct_names_including_the_prefix() {
        let mut groups = (0..15).map(|i| format!("kubecove:{i}")).collect::<Vec<_>>();
        groups.push(format!("kubecove:{}", "a".repeat(247)));
        assert_eq!(groups_problem(&groups), None);
        groups.last_mut().unwrap().push('a');
        assert!(groups_problem(&groups).unwrap().contains("256"));
        groups.pop();
        groups.extend(["kubecove:a".to_owned(), "kubecove:b".to_owned()]);
        assert!(groups_problem(&groups).unwrap().contains("16"));
    }

    #[test]
    fn only_printable_kubecove_names_are_saved() {
        let valid = vec!["kubecove:team-a".to_owned(), "kubecove:x".to_owned()];
        assert_eq!(groups_problem(&valid), None);
        for invalid in [
            "platform-admins",
            "kubecove:",
            "kubecove: a",
            "kubecove:a ",
            "kubecove:a\tb",
        ] {
            let problem = groups_problem(&[invalid.to_owned()]);
            assert_eq!(
                problem.as_deref(),
                Some(
                    format!(
                        "\"{invalid}\" is not a KubeCove group. Names start with kubecove: and use printable ASCII."
                    )
                    .as_str()
                ),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn a_person_is_named_by_display_name_then_subject() {
        assert_eq!(person_label(Some("Anna Berg"), "6f1c"), "Anna Berg");
        assert_eq!(person_label(Some(""), "6f1c"), "6f1c");
        assert_eq!(person_label(None, "6f1c"), "6f1c");
    }
}
