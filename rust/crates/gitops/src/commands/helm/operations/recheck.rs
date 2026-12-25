//! Repeats every check of the review before the first write. It writes nothing itself.
use super::{
    ReviewedHelmOperation,
    access::{Refusal, check_records},
    crds,
    hooks::ReviewedHook,
    objects::{READ_CONCURRENCY, Release},
    record::RecordStore,
    state,
    write::{Expected, Verdict, Write},
};
use crate::commands::ClusterAccess;
use crate::models::{AppError, AppErrorKind, PlanItemReviewState};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use kube::Client;
use kubecove_kube::commands::helpers::write_outcome::plain_error;
use std::collections::BTreeSet;

pub(super) async fn recheck(reviewed: &ReviewedHelmOperation) -> Result<(), AppError> {
    let client = bound_client(reviewed).await?;
    let hidden = |error: AppError| {
        // The source of the error can quote what the message hides.
        AppError::new(reviewed.sensitive.text(&error.message), error.kind)
    };
    check_history(&client, reviewed).await.map_err(hidden)?;
    let expected = &reviewed.expected;
    stream::iter(0..expected.len())
        .map(|index| check_identity(&client, &expected[index]))
        .buffer_unordered(READ_CONCURRENCY)
        .try_collect::<()>()
        .await
        .map_err(hidden)?;

    let target = &reviewed.target;
    check_records(
        &client,
        state::record_verbs(reviewed.operation),
        reviewed.storage,
        &target.namespace,
    )
    .await
    .map_err(refused)?;
    let foreign = reviewed
        .crds
        .iter()
        .filter_map(|crd| crd.write.as_ref())
        .find_map(crds::refusal);
    if let Some(reason) = foreign {
        return Err(AppError::new(reason, AppErrorKind::Validation));
    }
    let writes: Vec<&Write> = reviewed
        .crds
        .iter()
        .filter_map(|crd| crd.write.as_ref())
        .chain(reviewed.items.iter().filter_map(|item| item.write.as_ref()))
        .collect();
    let writes = &writes;
    stream::iter(0..writes.len())
        .map(|index| check_write(&client, writes[index]))
        .buffer_unordered(READ_CONCURRENCY)
        .try_collect::<()>()
        .await
        .map_err(hidden)?;
    let hooks = &reviewed.hooks;
    stream::iter(0..hooks.len())
        .map(|index| check_hook(&client, reviewed.release(), &hooks[index]))
        .buffer_unordered(READ_CONCURRENCY)
        .try_collect::<()>()
        .await
        .map_err(hidden)
}

/// A client for exactly the connection that was reviewed.
pub(super) async fn bound_client(reviewed: &ReviewedHelmOperation) -> Result<Client, AppError> {
    let access = ClusterAccess::resolve(reviewed.kubeconfig_env_var.as_deref())?;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "The kubeconfig source changed since the review. Review the operation again.",
            AppErrorKind::Validation,
        ));
    }
    access
        .confirmed_operation_client_bound(
            &reviewed.target.cluster_context,
            &reviewed.connection_fingerprint,
        )
        .await
}

fn changed(what: &str) -> AppError {
    AppError::new(
        format!("{what} changed since the review. Review the operation again."),
        AppErrorKind::Validation,
    )
}

/// Any new, changed or removed record means that someone else worked on the release.
async fn check_history(client: &Client, reviewed: &ReviewedHelmOperation) -> Result<(), AppError> {
    let target = &reviewed.target;
    let now = RecordStore::new(client, reviewed.storage, target)
        .identities()
        .await?;
    let now: BTreeSet<_> = now
        .iter()
        .map(|(name, identity)| (name, &identity.uid, &identity.resource_version))
        .collect();
    let then: BTreeSet<_> = reviewed
        .record
        .reviewed
        .iter()
        .map(|record| {
            (
                &record.name,
                &record.identity.uid,
                &record.identity.resource_version,
            )
        })
        .collect();
    if now == then {
        return Ok(());
    }
    Err(changed(&format!(
        "Release {}/{}",
        target.namespace, target.name
    )))
}

/// Reads the metadata only, so the values of a Secret stay on the server.
async fn check_identity(client: &Client, expected: &Expected) -> Result<(), AppError> {
    let target = &expected.target;
    let live = target
        .api(client)
        .get_metadata_opt(&target.name)
        .await
        .map_err(|error| {
            let error = plain_error(error);
            AppError::new(
                format!("Could not read {}: {}", target.title(), error.message),
                error.kind,
            )
        })?;
    let same = match (&live, &expected.identity) {
        (None, None) => true,
        (Some(live), Some(identity)) => {
            live.metadata.uid.as_deref() == Some(identity.uid.as_str())
                && live.metadata.resource_version.as_deref()
                    == Some(identity.resource_version.as_str())
        }
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(changed(&target.title()))
    }
}

async fn check_write(client: &Client, write: &Write) -> Result<(), AppError> {
    match write.examine(client).await? {
        Verdict::Refused(refusal) => Err(refused(Refusal {
            reason: format!("{}: {}", write.target.title(), refusal.reason),
            ..refusal
        })),
        Verdict::Ready(after) if write.live.is_some() && after != write.after => {
            Err(changed(&format!("The dry run of {}", write.target.title())))
        }
        Verdict::Ready(_) => Ok(()),
    }
}

async fn check_hook(
    client: &Client,
    release: Release<'_>,
    hook: &ReviewedHook,
) -> Result<(), AppError> {
    let title = hook.write.target.title();
    if !hook.is_as_reviewed(client, release).await? {
        return Err(changed(&title));
    }
    hook.examine(client).await?.map_err(|refusal| {
        refused(Refusal {
            reason: format!("{title}: {}", refusal.reason),
            ..refusal
        })
    })
}

fn refused(refusal: Refusal) -> AppError {
    let kind = if refusal.state == PlanItemReviewState::Denied {
        AppErrorKind::Forbidden
    } else {
        AppErrorKind::Validation
    };
    AppError::new(refusal.reason, kind)
}
