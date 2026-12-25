//! The account and users `src/lib/tauri-dev-mock-account.ts` serves to the web driver.
//! The same `src/lib/account-mocks.json` feeds both, so the scripts cannot drift.
use super::Fixture;
use kubecove_gpui::backend::Read;
use kubecove_lib::models::{
    AccessRefusal, AppError, AppErrorKind, KubecoveUser, KubecoveUserChange, KubecoveUserState,
    KubecoveUserUpdate, KubecoveUsers, MyAccount, MyWorkspace, MyWorkspaceSaved, MyWorkspaceUpdate,
    MyWorkspaces,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Mutex;

const MOCKS: &str = include_str!("../../../../src/lib/account-mocks.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mocks {
    refusal: AccessRefusal,
    scripts: HashMap<String, Script>,
}

/// One account script: what My Account reads and what the Users list holds.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Script {
    account: MyAccount,
    users: Option<KubecoveUsers>,
    /// Fails the users read until another script is served.
    users_error: Option<String>,
    /// The workspaces the server keeps for this person. Absent where it keeps none.
    workspaces: Option<Vec<MyWorkspace>>,
}

fn mocks() -> Mocks {
    serde_json::from_str(MOCKS).expect("account-mocks.json matches the Rust models")
}

fn script(name: &str) -> Script {
    mocks()
        .scripts
        .get(name)
        .unwrap_or_else(|| panic!("unknown account script {name}"))
        .clone()
}

/// The script a scenario serves. Nothing configured means `local`, as the web mock does.
#[derive(Default)]
pub(super) struct AccountMocks {
    current: Mutex<Option<Script>>,
    workspaces: WorkspaceServer,
    /// A remote host keeps its own preferences in memory, apart from this computer's.
    pub(super) remote_preferences: kubecove_gpui::preferences::Store,
}

/// What a server keeps for the signed-in person. `None` where it keeps nothing.
#[derive(Default)]
pub struct WorkspaceServer(pub Mutex<Option<Vec<MyWorkspace>>>);

#[allow(dead_code)]
impl WorkspaceServer {
    pub fn keeps(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
    pub fn list(&self) -> MyWorkspaces {
        let kept = self.0.lock().unwrap().clone();
        MyWorkspaces {
            available: kept.is_some(),
            workspaces: kept.unwrap_or_default(),
        }
    }
    /// Merges as the server does.
    pub fn save(&self, update: MyWorkspaceUpdate) -> MyWorkspaceSaved {
        let mut guard = self.0.lock().unwrap();
        let kept = guard.get_or_insert_default();
        let Some(stored) = kept.iter_mut().find(|workspace| workspace.id == update.id) else {
            if update.base.is_some() {
                return MyWorkspaceSaved::Deleted;
            }
            kept.push(MyWorkspace {
                id: update.id,
                document: update.document.clone(),
            });
            return MyWorkspaceSaved::Saved {
                document: update.document,
            };
        };
        let merged =
            kubecove_lib::control::merge(update.base.as_ref(), &update.document, &stored.document);
        let Some(document) = merged else {
            return MyWorkspaceSaved::Conflict {
                document: stored.document.clone(),
            };
        };
        stored.document.clone_from(&document);
        MyWorkspaceSaved::Saved { document }
    }
    pub fn delete(&self, id: &str) {
        if let Some(kept) = self.0.lock().unwrap().as_mut() {
            kept.retain(|workspace| workspace.id != id);
        }
    }
}

/// The refusal the server gives a sign-in with no cluster access.
pub(super) fn refusal() -> AccessRefusal {
    mocks().refusal
}

fn ready<T: Send + 'static>(value: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { value })
}

/// The mock's own error for a confirmed change the server would refuse.
fn change_error(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

// The fixture also compiles into native and visual tests without parity actions.
#[allow(dead_code)]
impl Fixture {
    /// Serves the named script from now on, as `configureAccountMock` does.
    pub fn configure_account(&self, name: &str) {
        let script = script(name);
        (*self.account.workspaces.0.lock().unwrap()).clone_from(&script.workspaces);
        *self.account.current.lock().unwrap() = Some(script);
    }

    /// Only an account that keeps workspaces needs the remote host's own store. Every other
    /// scenario keeps its workspace while it connects.
    pub(super) fn preference_store(&self) -> &kubecove_gpui::preferences::Store {
        if self.account.workspaces.keeps() && self.runtime_endpoint() != "local" {
            &self.account.remote_preferences
        } else {
            &self.preferences
        }
    }
    pub(super) fn my_workspaces_read(&self) -> Read<MyWorkspaces> {
        ready(Ok(self.account.workspaces.list()))
    }
    pub(super) fn save_my_workspace_read(
        &self,
        update: MyWorkspaceUpdate,
    ) -> Read<MyWorkspaceSaved> {
        ready(Ok(self.account.workspaces.save(update)))
    }
    pub(super) fn delete_my_workspace_read(&self, id: &str) -> Read<()> {
        self.account.workspaces.delete(id);
        ready(Ok(()))
    }

    fn current(&self) -> Script {
        self.account
            .current
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| script("local"))
    }

    pub(super) fn my_account_read(&self) -> Read<MyAccount> {
        ready(Ok(self.current().account))
    }

    /// The Users list. A script without one is a person who may not list users.
    pub(super) fn kubecove_users_read(&self) -> Read<KubecoveUsers> {
        let current = self.current();
        if let Some(message) = current.users_error {
            return ready(Err(AppError::new(message, AppErrorKind::Network)));
        }
        match current.users {
            Some(users) => ready(Ok(users)),
            None => ready(Err(AppError::new(
                "users.kubecove.io is forbidden",
                AppErrorKind::Forbidden,
            ))),
        }
    }

    /// Applies a confirmed change the way `updateUserMock` does: the review's version must
    /// still match, and the object's version moves on.
    pub(super) fn update_kubecove_user_read(
        &self,
        update: KubecoveUserUpdate,
    ) -> Read<KubecoveUser> {
        let mut guard = self.account.current.lock().unwrap();
        let current = guard.get_or_insert_with(|| script("local"));
        let Some(users) = current.users.as_mut() else {
            return ready(Err(AppError::new(
                "users.kubecove.io is forbidden",
                AppErrorKind::Forbidden,
            )));
        };
        let Some(user) = users
            .users
            .iter_mut()
            .find(|candidate| candidate.name == update.name)
        else {
            return ready(Err(change_error("confirm this change to the user first")));
        };
        if update.confirmation != user.name {
            return ready(Err(change_error("confirm this change to the user first")));
        }
        if update.resource_version != user.resource_version {
            return ready(Err(change_error(
                "This user changed since you opened it. Refresh and review the change again.",
            )));
        }
        match update.change {
            KubecoveUserChange::Create { .. } => user.exists = true,
            KubecoveUserChange::SetGroups { groups } => user.groups = groups,
            KubecoveUserChange::Block => {
                user.blocked = true;
                user.state = KubecoveUserState::Blocked;
            }
            KubecoveUserChange::Unblock => {
                user.blocked = false;
                user.state = KubecoveUserState::Active;
            }
            KubecoveUserChange::SignOutEverywhere => {
                user.sign_ins_not_before = Some("2026-12-24T09:00:00Z".to_owned());
            }
        }
        let version: u64 = user
            .resource_version
            .as_deref()
            .and_then(|version| version.parse().ok())
            .unwrap_or(0);
        user.resource_version = Some((version + 1).to_string());
        ready(Ok(user.clone()))
    }
}

/// The account reads of the fixture's `Backend`.
macro_rules! controlled {
    () => {
        fn my_account(
            &self,
            _cluster_context: Option<String>,
        ) -> Read<kubecove_lib::models::MyAccount> {
            self.my_account_read()
        }
        fn kubecove_users(&self) -> Read<kubecove_lib::models::KubecoveUsers> {
            self.kubecove_users_read()
        }
        fn update_kubecove_user(
            &self,
            update: kubecove_lib::models::KubecoveUserUpdate,
        ) -> Read<kubecove_lib::models::KubecoveUser> {
            self.update_kubecove_user_read(update)
        }
        fn forget_remote_workspaces(&self) -> Result<(), kubecove_lib::models::AppError> {
            self.account.remote_preferences.forget_workspaces()
        }
        fn my_workspaces(&self) -> Read<kubecove_lib::models::MyWorkspaces> {
            self.my_workspaces_read()
        }
        fn save_my_workspace(
            &self,
            update: kubecove_lib::models::MyWorkspaceUpdate,
        ) -> Read<kubecove_lib::models::MyWorkspaceSaved> {
            self.save_my_workspace_read(update)
        }
        fn delete_my_workspace(&self, id: String) -> Read<()> {
            self.delete_my_workspace_read(&id)
        }
    };
}
pub(super) use controlled;
