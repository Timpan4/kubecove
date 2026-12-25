//! The signed-in person's saved workspaces (ADR 0056). `KubeCove`'s own account stores them, so
//! the owner always comes from the verified session.

use super::account::{AccountStore, WorkspaceOwner};
use crate::models::{AppError, AppErrorKind, MyWorkspaceSaved, MyWorkspaceUpdate, MyWorkspaces};
use crate::runtime::State;

pub async fn list_my_workspaces(
    account: State<'_, AccountStore>,
) -> Result<MyWorkspaces, AppError> {
    let Some(owner) = account.workspaces()? else {
        return Ok(MyWorkspaces::default());
    };
    match owner.source.list(&owner.user).await {
        Ok(workspaces) => Ok(MyWorkspaces {
            available: true,
            workspaces,
        }),
        // An older chart has no `Workspace` resource. Clients then keep workspaces themselves.
        Err(error) if error.kind == AppErrorKind::NotFound => Ok(MyWorkspaces::default()),
        Err(error) => Err(error),
    }
}

fn owner(account: &AccountStore) -> Result<WorkspaceOwner, AppError> {
    account.workspaces()?.ok_or_else(|| {
        AppError::new(
            "this KubeCove server does not keep workspaces",
            AppErrorKind::UnsupportedOperation,
        )
    })
}

pub async fn save_my_workspace(
    update: MyWorkspaceUpdate,
    account: State<'_, AccountStore>,
) -> Result<MyWorkspaceSaved, AppError> {
    let owner = owner(account.inner())?;
    owner.source.save(&owner.user, update).await
}

pub async fn delete_my_workspace(
    id: String,
    account: State<'_, AccountStore>,
) -> Result<(), AppError> {
    let owner = owner(account.inner())?;
    owner.source.delete(&owner.user, &id).await
}
