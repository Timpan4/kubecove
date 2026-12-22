//! Host composition and the stable command API used by desktop and server.

#[cfg(feature = "bench-support")]
pub mod bench_support;

pub use kubecove_gitops::commands::*;
#[cfg(feature = "bench-support")]
pub(crate) use kubecove_host::usage;
pub use kubecove_host::usage::{AppUsageMonitor, get_app_usage_metrics};
pub use kubecove_inspection::commands::*;
pub use kubecove_kube::commands::*;
pub use kubecove_live::commands::*;

use crate::{
    models::{AppError, CancelWorkspaceRequestsResult},
    runtime::State,
};

// Workspace changes coordinate infrastructure and GitOps without a back-edge
// from client cancellation into Argo connection management.
pub async fn cancel_workspace_requests(
    registry: State<'_, BackendCancellationRegistry>,
    live_store: State<'_, ClusterLiveStore>,
    argo_connections: State<'_, ArgoConnectionStore>,
) -> Result<CancelWorkspaceRequestsResult, AppError> {
    let cancelled_requests = registry.cancel_all();
    let client_generation = helpers::client_cache::rotate_client_generation();
    let cancelled_loads = live_store.cancel_loading();
    argo_connections.close_all().await?;
    // After a 10k-Pod workspace closed, the desktop host's allocator held 478 MiB
    // of freed response buffers against 73 MiB in use.
    let _ = tokio::task::spawn_blocking(release_freed_heap).await;
    Ok(CancelWorkspaceRequestsResult {
        cancelled_requests,
        cancelled_loads,
        client_generation,
    })
}

/// glibc keeps freed pages in its per-thread arenas for the life of the process,
/// so without this the host stays at its peak after large responses are freed.
pub fn release_freed_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim takes no pointers and only releases glibc's own free pages.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Maps every buffer of 1 MiB or more on its own, so freeing it returns it to the
/// system at once. By default glibc raises that size, up to 32 MiB, each time a
/// mapped buffer is freed. Later response buffers then land in the arenas and stay
/// there. Call it before other threads start.
pub fn map_large_allocations() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const MIN_MAPPED_BYTES: libc::c_int = 1024 * 1024;

        // SAFETY: mallopt takes no pointers and only sets an allocator tunable.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, MIN_MAPPED_BYTES);
        }
    }
}
