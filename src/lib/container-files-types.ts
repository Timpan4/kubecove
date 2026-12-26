/** Mirrors `rust/crates/models/src/container_files.rs`: reviewed container file transfer (ADR 0049). */

/** The most bytes one transfer may move, in either direction. */
export const MAX_CONTAINER_TRANSFER_BYTES = 512 * 1024 * 1024;

/** The exact container the user is looking at. Another Pod with the same name is refused. */
export interface ContainerFileTarget {
	clusterContext: string;
	namespace: string;
	podName: string;
	podUid: string;
	container: string;
}

export interface ContainerFilesRequest {
	target: ContainerFileTarget;
	/** An absolute directory path in the container. */
	path: string;
	kubeconfigEnvVar?: string;
}

/**
 * A symlink is never followed. A special file is a device, socket or pipe and cannot be transferred.
 * `unknown` means the container has no tool that tells, so the review finds out.
 */
export type ContainerFileKind = "file" | "directory" | "symlink" | "special" | "unknown";

export interface ContainerFileEntry {
	name: string;
	kind: ContainerFileKind;
	size?: number;
	modifiedAt?: string;
}

/** One directory level, directories first and then by name. */
export interface ContainerFilesListing {
	/** The normalized path that was read. */
	path: string;
	/** Absent at `/`. */
	parent?: string;
	entries: ContainerFileEntry[];
	/** The directory holds more entries than one read returns. */
	truncated: boolean;
	/** What the read could not show, such as sizes in a container without `find`. */
	note?: string;
}

/** `download` is from the container to this computer. */
export type ContainerTransferDirection = "download" | "upload";

/** The local file the user picked. The bytes that arrive must match it. */
export interface ContainerUploadSource {
	/** The file's own name, for display. */
	fileName: string;
	size: number;
	/** Lowercase hex. */
	sha256: string;
}

export interface ContainerTransferRequest {
	target: ContainerFileTarget;
	direction: ContainerTransferDirection;
	/**
	 * The absolute path of the file, or of the directory to download as a tar archive. For an upload
	 * it is the full path of the new file.
	 */
	path: string;
	/** Required for an upload and refused for a download. */
	source?: ContainerUploadSource;
	/** Consent to replace the file at `path`. Only an upload reads it. */
	overwrite?: boolean;
	kubeconfigEnvVar?: string;
}

export interface ContainerTransferReview {
	/** Absent while the file exists and `overwrite` is false. Review again with it set. */
	reviewId?: string;
	target: ContainerFileTarget;
	direction: ContainerTransferDirection;
	/** The normalized path. */
	path: string;
	/** A directory is downloaded as one uncompressed tar archive. */
	archive: boolean;
	/** The local name to suggest for a download, or the picked file's name. */
	fileName: string;
	/** Absent for a directory, whose size is not known before the copy. */
	size?: number;
	/** The local file's digest. Set for an upload. */
	sha256?: string;
	/** The file that an upload replaces. */
	existing?: ContainerFileEntry;
	overwrite: boolean;
	maxBytes: number;
	/** What happens on confirmation, in one or two sentences. */
	effect: string;
	/** Facts to read before confirming, most important first. */
	warnings: string[];
}

/** After `copying` and `verifying` the transfer is over. `unconfirmed` may or may not have put the file in place. */
export type ContainerTransferState = "copying" | "verifying" | "completed" | "failed" | "cancelled" | "unconfirmed";

export type ContainerTransferFailureKind =
	| "helperMissing"
	| "denied"
	| "targetChanged"
	| "fileChanged"
	| "checksumMismatch"
	| "tooLarge"
	| "connectionLost"
	| "localFile"
	| "container";

export interface ContainerTransferFailure {
	kind: ContainerTransferFailureKind;
	/** Also says what was left behind, if anything. */
	message: string;
}

export interface ContainerTransferVerification {
	/** True only when the container computed the same SHA-256. */
	verified: boolean;
	message: string;
}

/** One transfer of this session. Its ID is the ID of the review that started it. */
export interface ContainerTransfer {
	id: string;
	target: ContainerFileTarget;
	direction: ContainerTransferDirection;
	path: string;
	archive: boolean;
	state: ContainerTransferState;
	transferredBytes: number;
	/** Absent for an archive. */
	totalBytes?: number;
	/** The digest of the bytes that moved, once all of them did. */
	sha256?: string;
	/** Set once a transfer completed. */
	verification?: ContainerTransferVerification;
	failure?: ContainerTransferFailure;
	/** What to know about a completed copy, such as unsafe paths inside an archive. */
	warnings: string[];
	startedAt: string;
	finishedAt?: string;
}
