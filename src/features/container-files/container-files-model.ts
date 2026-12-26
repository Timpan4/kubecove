import type { ContainerFileEntry, ContainerFileKind, ContainerTransfer, ContainerTransferDirection, ContainerTransferReview } from "@/lib/container-files-types";

const KINDS = {
	directory: "Directory",
	file: "File",
	symlink: "Symbolic link",
	special: "Special file",
	unknown: "Unknown",
} satisfies Record<ContainerFileKind, string>;
const UNITS = ["B", "KiB", "MiB", "GiB", "TiB"];

export const kindLabel = (kind: ContainerFileKind) => KINDS[kind];
/** A link is never followed, and a device, socket or pipe has no content to copy. */
export const canDownload = ({ kind }: ContainerFileEntry) => kind !== "symlink" && kind !== "special";
export const childPath = (directory: string, name: string) => `${directory === "/" ? "" : directory}/${name}`;
export const parentPath = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";

/** `512 B`, `18 KiB`, `2.4 MiB`: one decimal below 10 unless it is whole. */
export function formatSize(bytes: number): string {
	let value = bytes, unit = 0;
	while (Math.round(value) >= 1024 && unit < UNITS.length - 1) {
		value /= 1024;
		unit += 1;
	}
	return `${value < 10 ? Math.round(value * 10) / 10 : Math.round(value)} ${UNITS[unit]}`;
}

export function reviewFacts(review: ContainerTransferReview): { label: string; value: string }[] {
	const { target, direction, existing } = review;
	const size = (value: number | undefined, missing: string) => (value === undefined ? missing : formatSize(value));
	return [
		{ label: "Namespace", value: target.namespace },
		{ label: "Pod", value: target.podName },
		{ label: "Container", value: target.container },
		{ label: "Path", value: review.path },
		{ label: "Size", value: size(review.size, "Not known before the copy") },
		...(review.sha256 ? [{ label: "SHA-256", value: review.sha256 }] : []),
		...(direction === "upload" ? [{ label: "Existing file", value: existing ? size(existing.size, "Size not known") : "None" }] : []),
		{ label: "Limit", value: formatSize(review.maxBytes) },
	];
}

/** Names the overwrite, also while its consent is still missing. */
export function confirmLabel(direction: ContainerTransferDirection, review: ContainerTransferReview | null): string {
	if (direction === "download") return "Download";
	return review?.existing ? "Upload and replace" : "Upload";
}

export type TransferProgress = Pick<ContainerTransfer, "state" | "transferredBytes" | "totalBytes"> & { verified?: boolean };

export const isRunning = ({ state }: Pick<ContainerTransfer, "state">) => state === "copying" || state === "verifying";

export function transferStatus({ verified, state, transferredBytes, totalBytes }: TransferProgress): string {
	switch (state) {
		case "copying":
			return `Copying, ${totalBytes ? `${Math.min(100, Math.floor((transferredBytes / totalBytes) * 100))}%` : formatSize(transferredBytes)}`;
		case "verifying":
			return "Verifying";
		case "completed":
			return verified ? "Completed" : "Completed, unverified";
		case "failed":
			return "Failed";
		case "cancelled":
			return "Cancelled";
		case "unconfirmed":
			return "Not confirmed";
	}
}
