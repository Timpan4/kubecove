//! Reviewed container file transfer (ADR 0049): browse one directory, review one transfer, then
//! follow it.
//!
//! The bytes never travel through these messages. A client streams them with the review ID, and
//! Rust owns the target, the path, the limits and the digest.

use serde::{Deserialize, Serialize};

/// The most bytes one transfer may move, in either direction.
pub const MAX_CONTAINER_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;
/// The most entries one directory read returns.
pub const MAX_CONTAINER_FILE_ENTRIES: usize = 2_000;

/// The exact container the user is looking at. Another Pod with the same name is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerFileTarget {
    pub cluster_context: String,
    pub namespace: String,
    pub pod_name: String,
    pub pod_uid: String,
    pub container: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerFilesRequest {
    pub target: ContainerFileTarget,
    /// An absolute directory path in the container.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerFileKind {
    File,
    Directory,
    /// Never followed. Open its target instead.
    Symlink,
    /// A device, socket or pipe. It cannot be transferred.
    Special,
    /// The container has no tool that tells. The review finds out.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFileEntry {
    pub name: String,
    pub kind: ContainerFileKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
}

/// One directory level, directories first and then by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFilesListing {
    /// The normalized path that was read.
    pub path: String,
    /// Absent at `/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub entries: Vec<ContainerFileEntry>,
    /// The directory holds more entries than one read returns.
    pub truncated: bool,
    /// What the read could not show, such as sizes in a container without `find`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerTransferDirection {
    /// From the container to this computer.
    Download,
    /// From this computer to the container.
    Upload,
}

/// The local file the user picked. The bytes that arrive must match it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerUploadSource {
    /// The file's own name, for display.
    pub file_name: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerTransferRequest {
    pub target: ContainerFileTarget,
    pub direction: ContainerTransferDirection,
    /// The absolute path of the file, or of the directory to download as a tar archive. For an
    /// upload it is the full path of the new file.
    pub path: String,
    /// Required for an upload and refused for a download.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ContainerUploadSource>,
    /// Consent to replace the file at `path`. Only an upload reads it.
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerTransferReview {
    /// Absent while the file exists and `overwrite` is false. Review again with it set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<String>,
    pub target: ContainerFileTarget,
    pub direction: ContainerTransferDirection,
    /// The normalized path.
    pub path: String,
    /// A directory is downloaded as one uncompressed tar archive.
    pub archive: bool,
    /// The local name to suggest for a download, or the picked file's name.
    pub file_name: String,
    /// Absent for a directory, whose size is not known before the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The local file's digest. Set for an upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The file that an upload replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<ContainerFileEntry>,
    pub overwrite: bool,
    pub max_bytes: u64,
    /// What happens on confirmation, in one or two sentences.
    pub effect: String,
    /// Facts to read before confirming, most important first.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerTransferState {
    Copying,
    /// The bytes moved. Size and digest are being compared.
    Verifying,
    Completed,
    Failed,
    Cancelled,
    /// The connection ended while the new file was put in place. It may or may not be there, and
    /// the upload is never sent again.
    Unconfirmed,
}

impl ContainerTransferState {
    #[must_use]
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Copying | Self::Verifying)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerTransferFailureKind {
    /// The container has no `tar`, `cat` or other tool the transfer needs.
    HelperMissing,
    Denied,
    /// The Pod or its container was replaced since the review.
    TargetChanged,
    /// The file changed since the review.
    FileChanged,
    ChecksumMismatch,
    TooLarge,
    ConnectionLost,
    /// The local file or destination could not be read or written.
    LocalFile,
    /// The container's tool failed. The message quotes it.
    Container,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerTransferFailure {
    pub kind: ContainerTransferFailureKind,
    /// Also says what was left behind, if anything.
    pub message: String,
}

/// Whether the copy was compared with the original. Set once a transfer completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerTransferVerification {
    /// True only when the container computed the same SHA-256.
    pub verified: bool,
    pub message: String,
}

/// One transfer of this session. Its ID is the ID of the review that started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerTransfer {
    pub id: String,
    pub target: ContainerFileTarget,
    pub direction: ContainerTransferDirection,
    pub path: String,
    pub archive: bool,
    pub state: ContainerTransferState,
    pub transferred_bytes: u64,
    /// Absent for an archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// The digest of the bytes that moved, once all of them did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<ContainerTransferVerification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ContainerTransferFailure>,
    /// What to know about a completed copy, such as unsafe paths inside an archive.
    pub warnings: Vec<String>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}
