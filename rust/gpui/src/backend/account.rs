//! My Account, `users.kubecove.io` and "Sign out everywhere" (ADR 0056). The local
//! backend reads this desktop's kubeconfig. A selected remote runs the same typed
//! commands on the server, so the account always describes the server's view.

macro_rules! defaults {
    () => {
        fn my_account(
            &self,
            _cluster_context: Option<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::MyAccount> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        fn kubecove_users(&self) -> $crate::backend::Read<kubecove_lib::models::KubecoveUsers> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        fn update_kubecove_user(
            &self,
            _update: kubecove_lib::models::KubecoveUserUpdate,
        ) -> $crate::backend::Read<kubecove_lib::models::KubecoveUser> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        /// Drops the workspaces that a remote host's preferences hold in memory. Never touches
        /// this computer's own.
        fn forget_remote_workspaces(&self) -> Result<(), kubecove_lib::models::AppError> {
            Ok(())
        }
        fn my_workspaces(&self) -> $crate::backend::Read<kubecove_lib::models::MyWorkspaces> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        fn save_my_workspace(
            &self,
            _update: kubecove_lib::models::MyWorkspaceUpdate,
        ) -> $crate::backend::Read<kubecove_lib::models::MyWorkspaceSaved> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        fn delete_my_workspace(&self, _id: String) -> $crate::backend::Read<()> {
            $crate::backend::settings_integrations::unavailable("Account unavailable")
        }
        fn remote_sign_out_everywhere(
            &self,
        ) -> $crate::backend::Read<$crate::backend::RemoteConnectionSummary> {
            $crate::backend::settings_integrations::unavailable("Remote host adapter unavailable")
        }
    };
}

macro_rules! native {
    () => {
        fn my_account(
            &self,
            cluster_context: Option<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::MyAccount> {
            let account = self.account.clone();
            self.read(async move {
                kubecove_lib::commands::get_my_account(
                    cluster_context,
                    None,
                    kubecove_lib::runtime::State::new(&account),
                )
                .await
            })
        }
        fn kubecove_users(&self) -> $crate::backend::Read<kubecove_lib::models::KubecoveUsers> {
            let account = self.account.clone();
            self.read(async move {
                kubecove_lib::commands::list_kubecove_users(kubecove_lib::runtime::State::new(
                    &account,
                ))
                .await
            })
        }
        fn update_kubecove_user(
            &self,
            update: kubecove_lib::models::KubecoveUserUpdate,
        ) -> $crate::backend::Read<kubecove_lib::models::KubecoveUser> {
            let account = self.account.clone();
            self.read(async move {
                kubecove_lib::commands::update_kubecove_user(
                    update,
                    kubecove_lib::runtime::State::new(&account),
                )
                .await
            })
        }
    };
}

/// Reads go to the selected server while one is selected. Sign-out everywhere always
/// goes to the server, as its sign-in does.
macro_rules! remote {
    () => {
        fn my_account(
            &self,
            cluster_context: Option<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::MyAccount> {
            if self.selected() {
                self.call(
                    "get_my_account",
                    serde_json::json!({"clusterContext": cluster_context, "kubeconfigEnvVar": null}),
                )
            } else {
                self.local.my_account(cluster_context)
            }
        }
        fn kubecove_users(&self) -> $crate::backend::Read<kubecove_lib::models::KubecoveUsers> {
            if self.selected() {
                self.call("list_kubecove_users", serde_json::json!({}))
            } else {
                self.local.kubecove_users()
            }
        }
        fn update_kubecove_user(
            &self,
            update: kubecove_lib::models::KubecoveUserUpdate,
        ) -> $crate::backend::Read<kubecove_lib::models::KubecoveUser> {
            if self.selected() {
                self.call("update_kubecove_user", serde_json::json!({"update": update}))
            } else {
                self.local.update_kubecove_user(update)
            }
        }
        fn forget_remote_workspaces(&self) -> Result<(), kubecove_lib::models::AppError> {
            self.preferences.forget_workspaces()
        }
        // Workspaces are kept per person on a server, so these never use the local backend.
        fn my_workspaces(&self) -> $crate::backend::Read<kubecove_lib::models::MyWorkspaces> {
            self.call("list_my_workspaces", serde_json::json!({}))
        }
        fn save_my_workspace(
            &self,
            update: kubecove_lib::models::MyWorkspaceUpdate,
        ) -> $crate::backend::Read<kubecove_lib::models::MyWorkspaceSaved> {
            self.call("save_my_workspace", serde_json::json!({"update": update}))
        }
        fn delete_my_workspace(&self, id: String) -> $crate::backend::Read<()> {
            self.call("delete_my_workspace", serde_json::json!({"id": id}))
        }
        fn remote_sign_out_everywhere(
            &self,
        ) -> $crate::backend::Read<$crate::backend::RemoteConnectionSummary> {
            let remote = self.remote.clone();
            self.local.read(async move {
                kubecove_host::remote::remote_sign_out_everywhere(
                    kubecove_lib::runtime::State::new(&remote),
                )
                .await
            })
        }
    };
}

pub(super) use {defaults, native, remote};
