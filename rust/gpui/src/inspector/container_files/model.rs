//! The words and numbers of the Container files section.

use kubecove_lib::models::{
    AppError, AppErrorKind, ContainerFileKind, ContainerTransfer, ContainerTransferDirection,
    ContainerTransferReview, ContainerTransferState, ResourceDetailsFull,
};

/// The containers that the Pod's status reports. Init containers are left out, because they end
/// before the Pod runs.
pub(super) fn containers(detail: &ResourceDetailsFull) -> impl Iterator<Item = &str> {
    let status = detail.status.as_ref();
    ["containerStatuses", "ephemeralContainerStatuses"]
        .into_iter()
        .flat_map(move |key| status.and_then(|status| status[key].as_array()))
        .flatten()
        .filter_map(|container| container["name"].as_str())
}

/// `512 B`, `18 KiB` or `2.4 MiB`.
pub(super) fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    let tenths = (value * 10.).round() / 10.;
    let decimals = usize::from(tenths < 10. && tenths.fract() != 0.);
    format!("{value:.decimals$} {}", UNITS[unit])
}

pub(super) fn kind(kind: ContainerFileKind) -> &'static str {
    match kind {
        ContainerFileKind::Directory => "Directory",
        ContainerFileKind::File => "File",
        ContainerFileKind::Symlink => "Symbolic link",
        ContainerFileKind::Special => "Special file",
        ContainerFileKind::Unknown => "Unknown",
    }
}

/// A link is never followed, and a device, socket or pipe has no content to copy.
pub(super) fn downloadable(kind: ContainerFileKind) -> bool {
    !matches!(
        kind,
        ContainerFileKind::Symlink | ContainerFileKind::Special
    )
}

pub(super) fn child(directory: &str, name: &str) -> String {
    format!("{}/{name}", directory.trim_end_matches('/'))
}

pub(super) fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => parent,
        _ => "/",
    }
}

pub(super) fn read_error_title(error: &AppError, requested: &str) -> String {
    if error.kind == AppErrorKind::UnsupportedOperation {
        "No file tools in this container".to_owned()
    } else {
        format!("Could not read {requested}")
    }
}

pub(super) fn direction(direction: ContainerTransferDirection) -> &'static str {
    match direction {
        ContainerTransferDirection::Download => "download",
        ContainerTransferDirection::Upload => "upload",
    }
}

pub(super) fn confirm_label(review: &ContainerTransferReview) -> &'static str {
    match review.direction {
        ContainerTransferDirection::Download => "Download",
        ContainerTransferDirection::Upload if review.existing.is_some() => "Upload and replace",
        ContainerTransferDirection::Upload => "Upload",
    }
}

/// What the review states about the transfer, as a label and its value.
pub(super) fn facts(review: &ContainerTransferReview) -> Vec<(&'static str, String)> {
    let target = &review.target;
    let mut facts = vec![
        ("Namespace", target.namespace.clone()),
        ("Pod", target.pod_name.clone()),
        ("Container", target.container.clone()),
        ("Path", review.path.clone()),
        (
            "Size",
            review
                .size
                .map_or_else(|| "Not known before the copy".to_owned(), size),
        ),
    ];
    if let Some(sha256) = &review.sha256 {
        facts.push(("SHA-256", sha256.clone()));
    }
    if review.direction == ContainerTransferDirection::Upload {
        let existing = match &review.existing {
            None => "None".to_owned(),
            Some(file) => file.size.map_or_else(|| "Size not known".to_owned(), size),
        };
        facts.push(("Existing file", existing));
    }
    facts.push(("Limit", size(review.max_bytes)));
    facts
}

pub(super) fn transfer_title(transfer: &ContainerTransfer) -> String {
    let word = match transfer.direction {
        ContainerTransferDirection::Download => "Download",
        ContainerTransferDirection::Upload => "Upload",
    };
    format!("{word} of {}", transfer.path)
}

pub(super) fn transfer_status(transfer: &ContainerTransfer) -> String {
    let text = match transfer.state {
        ContainerTransferState::Copying => {
            let moved = transfer.transferred_bytes;
            return match transfer.total_bytes {
                Some(total) if total > 0 => {
                    format!("Copying, {}%", moved.min(total).saturating_mul(100) / total)
                }
                _ => format!("Copying, {}", size(moved)),
            };
        }
        ContainerTransferState::Verifying => "Verifying",
        ContainerTransferState::Completed
            if !transfer.verification.as_ref().is_some_and(|v| v.verified) =>
        {
            "Completed, unverified"
        }
        ContainerTransferState::Completed => "Completed",
        ContainerTransferState::Failed => "Failed",
        ContainerTransferState::Cancelled => "Cancelled",
        ContainerTransferState::Unconfirmed => "Not confirmed",
    };
    text.to_owned()
}

/// Whether the checksum matched, or why the transfer ended.
pub(super) fn transfer_detail(transfer: &ContainerTransfer) -> Option<&str> {
    let verification = transfer.verification.as_ref().map(|item| &item.message);
    let failure = transfer.failure.as_ref().map(|item| &item.message);
    verification.or(failure).map(String::as_str)
}
