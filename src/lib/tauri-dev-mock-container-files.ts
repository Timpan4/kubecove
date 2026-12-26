import type {
	ContainerFileEntry,
	ContainerFilesListing,
	ContainerFilesRequest,
	ContainerTransfer,
	ContainerTransferFailureKind,
	ContainerTransferRequest,
	ContainerTransferReview,
	ContainerTransferVerification,
} from "./container-files-types";
import { MAX_CONTAINER_TRANSFER_BYTES } from "./container-files-types";
import type { MockArgs, MockHandler } from "./tauri-dev-mock-contract";

// Reviewed container file transfer (`e2e/parity/scenarios/container-files.json`).
// Texts read as `live/src/commands/container_files` writes them.

export const CONTAINER_FILE_STATES = [
	"base",
	/** The container has none of the tools. */
	"helper-missing",
	"denied",
	/** Another Pod has the name now. */
	"pod-replaced",
	/** The Pod is replaced between the review and the transfer. */
	"replaced-after-review",
	/** The next transfer stops halfway until `release`, a cancel or a failure. */
	"hold",
	"release",
	"no-checksum-tool",
	"checksum-mismatch",
	/** The file grows past the limit during the copy. */
	"too-large",
	"connection-lost",
	/** The answer to the last step of an upload is lost. */
	"unconfirmed",
] as const;
export type ContainerFilesMockState = (typeof CONTAINER_FILE_STATES)[number];

const STARTED = "2026-06-29T10:00:00Z";
const FINISHED = "2026-06-29T10:00:04Z";
const MODIFIED = "2026-06-28T09:30:00Z";
const DOWNLOAD_SHA = "3f0c1b7a5e9d24866b1fa0c7d8e2935412ab6cde7f80912345ab67cd89ef0123";

const file = (name: string, size: number): ContainerFileEntry => ({ name, kind: "file", size, modifiedAt: MODIFIED });
const directory = (name: string): ContainerFileEntry => ({ name, kind: "directory", modifiedAt: MODIFIED });
const DIRECTORIES = new Map<string, ContainerFileEntry[]>([
	["/", [directory("app"), directory("etc"), directory("tmp")]],
	["/app", [
		directory("config"),
		{ name: "app.sock", kind: "special", modifiedAt: MODIFIED },
		file("core.dump", 734_003_200),
		{ name: "current.log", kind: "symlink", modifiedAt: MODIFIED },
		file("server.log", 18_432),
	]],
	["/app/config", [file("settings.yaml", 512)]],
	["/etc", [directory("credentials"), file("hosts", 214)]],
	["/etc/credentials", [file("password", 24)]],
	["/mnt", [directory("node")]],
	["/mnt/node", [directory("logs")]],
	["/mnt/node/logs", [file("kubelet.log", 9_216)]],
	["/proc/1", [file("environ", 0), directory("root")]],
	["/proc/1/root/app", [file("server.log", 18_432)]],
	["/tmp", []],
]);
const NODE_MOUNT = "/mnt/node/logs";
const REFUSED_MOUNTS = [
	{ path: "/etc/credentials", volume: "Secret volume credentials", reason: "KubeCove does not copy Secret values out of a container." },
	{ path: NODE_MOUNT, volume: "hostPath volume node-logs", reason: "KubeCove does not copy the node's files, which can hold Secret values." },
];

let state: ContainerFilesMockState = "base";
let sequence = 0;
let writes = 0;
let pending: { review: ContainerTransferReview; id: string } | null = null;
let transfer: ContainerTransfer | null = null;
let hold = false;
let wake: (() => void) | null = null;
/** Files that uploads added since the last setup, by directory. */
const uploaded = new Map<string, ContainerFileEntry[]>();

const entriesOf = (path: string) => {
	const entries = DIRECTORIES.get(path);
	return entries && [...entries, ...(uploaded.get(path) ?? [])];
};

export function configureContainerFiles(next: ContainerFilesMockState): void {
	if (next === "release") {
		state = "base";
		hold = false;
	} else if (next === "hold") {
		hold = true;
	} else {
		if (next === "base") {
			hold = false;
			writes = 0;
			pending = null;
			transfer = null;
			uploaded.clear();
		}
		state = next;
	}
	// A held transfer meets the new state.
	if (next !== "hold") wake?.();
}

/** Uploads that put a file in place since the last setup. */
export const containerFileWrites = () => writes;

const validation = (message: string) => ({ kind: "validation", message });
const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);

function normalize(path: string): string {
	if (!path.startsWith("/")) throw validation("Enter an absolute path in the container, such as /app.");
	const parts = path.split("/").filter((part) => part && part !== ".");
	if (parts.includes("..")) throw validation("A container path cannot contain '..'.");
	return `/${parts.join("/")}`;
}

const isWithin = (path: string, directory: string) => path === directory || path.startsWith(directory === "/" ? "/" : `${directory}/`);

/** No Secret value and no file of the node may leave the container. A path in another process's root has the same mounts. */
function refuseMounts(path: string): void {
	const inRoot = /^\/proc\/\d+\/root(\/.+)$/.exec(path)?.[1];
	if (!inRoot && isWithin(path, "/proc")) throw validation(`${path} is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied.`);
	const mounted = inRoot ?? path;
	for (const mount of REFUSED_MOUNTS) {
		const volume = `${mount.volume} (${mount.path}). ${mount.reason}`;
		if (isWithin(mounted, mount.path)) throw validation(`${path} is on ${volume}`);
		if (isWithin(mount.path, mounted)) throw validation(`${path} contains ${volume} Download a narrower directory instead.`);
	}
}

function reach(request: ContainerFilesRequest | ContainerTransferRequest, tool: string): void {
	const { container, namespace } = request.target;
	if (state === "helper-missing") throw { kind: "unsupportedOperation", message: `Container ${container} has no ${tool}. Use a debug container to reach its files.` };
	if (state === "denied") throw { kind: "forbidden", message: `Kubernetes denied exec into Pods in namespace ${namespace}.` };
	if (state === "pod-replaced") throw { kind: "liveSessionTargetUnavailable", message: "The Pod was replaced." };
}

export function containerFilesMock(request: ContainerFilesRequest): ContainerFilesListing {
	const path = normalize(request.path);
	reach(request, "ls");
	const entries = entriesOf(path);
	if (!entries) throw { kind: "notFound", message: `${path} was not found in container ${request.target.container}.` };
	return { path, ...(path !== "/" && { parent: parentOf(path) }), entries, truncated: false };
}

export function containerTransferReviewMock(request: ContainerTransferRequest): ContainerTransferReview {
	const { target, direction, source, overwrite = false } = request;
	const { container } = target;
	const path = normalize(request.path);
	const upload = direction === "upload";
	reach(request, upload ? "tar" : "stat");
	const entry = entriesOf(parentOf(path))?.find(({ name }) => name === nameOf(path));
	const base = { target, direction, path, overwrite, maxBytes: MAX_CONTAINER_TRANSFER_BYTES };
	const id = `mock-container-transfer-${++sequence}`;
	let review: ContainerTransferReview;
	if (upload) {
		if (!source) throw validation("Pick a file to upload.");
		if (source.size > MAX_CONTAINER_TRANSFER_BYTES) throw validation(`${source.fileName} is larger than the 512 MiB limit.`);
		if (!DIRECTORIES.has(parentOf(path))) throw { kind: "notFound", message: `${parentOf(path)} was not found in container ${container}.` };
		const kernel = ["/proc", "/sys", "/dev"].find((root) => isWithin(path, root));
		if (kernel) throw validation(`Nothing can be uploaded to ${parentOf(path)}. KubeCove writes no files below ${kernel}.`);
		if (entry && entry.kind !== "file") throw validation(`${path} is not a regular file, so it cannot be replaced.`);
		review = {
			...base, archive: false, fileName: source.fileName, size: source.size, sha256: source.sha256,
			...(entry && { existing: entry }),
			...((!entry || overwrite) && { reviewId: id }),
			effect: entry ? `Replace ${path} in container ${container} with ${source.fileName}.` : `Write ${source.fileName} to ${path} in container ${container}.`,
			warnings: [
				isWithin(path, NODE_MOUNT)
					? "The file is written to the node, on hostPath volume node-logs. It stays there when the Pod is gone, and the node and other Pods can use it."
					: `The file is lost when container ${container} restarts. To keep the change, make it in the image or its source.`,
				...(entry ? ["The new file keeps the old file's mode, but not its owner."] : []),
			],
		};
	} else {
		if (!entry) throw { kind: "notFound", message: `${path} was not found in container ${container}.` };
		if (entry.kind === "symlink") throw validation(`${path} is a symbolic link. Open its target instead.`);
		if (entry.kind === "special") throw validation(`${path} is a device, socket or pipe, so it cannot be copied.`);
		if ((entry.size ?? 0) > MAX_CONTAINER_TRANSFER_BYTES) throw validation(`${path} is larger than the 512 MiB limit.`);
		refuseMounts(path);
		const archive = entry.kind === "directory";
		review = {
			...base, reviewId: id, archive, overwrite: false,
			fileName: archive ? `${entry.name}.tar` : entry.name,
			...(!archive && { size: entry.size }),
			effect: archive
				? `Copy ${path} and everything below it from container ${container} to this computer as one tar archive. KubeCove does not unpack it.`
				: `Copy ${path} from container ${container} to this computer. Nothing changes in the container.`,
			warnings: [],
		};
	}
	pending = review.reviewId ? { review, id } : null;
	return review;
}

/** How the reviewed transfer ends in `state`. */
function outcome(review: ContainerTransferReview, state: ContainerFilesMockState): Partial<ContainerTransfer> {
	const upload = review.direction === "upload";
	const failed = (kind: ContainerTransferFailureKind, message: string): Partial<ContainerTransfer> => ({ state: "failed", failure: { kind, message }, finishedAt: FINISHED });
	const kept = upload ? `The partial file was removed, and ${review.path} did not change.` : "It was not saved.";
	switch (state) {
		case "replaced-after-review":
			return { ...failed("targetChanged", "Nothing was copied. The Pod was replaced."), transferredBytes: 0 };
		case "checksum-mismatch":
			return failed("checksumMismatch", `${upload ? "The bytes that arrived do not match the picked file." : "The copy does not match the file in the container."} ${kept}`);
		case "too-large":
			return failed("tooLarge", `The copy passed the 512 MiB limit. ${kept}`);
		case "connection-lost":
			return failed("connectionLost", upload
				? `The connection to the container ended during the copy. ${review.path} did not change, but a partial file can be left in ${parentOf(review.path)}.`
				: "The connection to the container ended during the copy. It was not saved.");
		case "unconfirmed":
			if (upload) return { ...failed("connectionLost", `The connection ended while ${review.path} was put in place, so it may or may not be there. KubeCove does not send it again. Check the directory first.`), state: "unconfirmed" };
	}
	const verification: ContainerTransferVerification = review.archive
		? { verified: false, message: "Not verified: an archive has no checksum in the container." }
		: state === "no-checksum-tool"
			? { verified: false, message: "Not verified: the container has no sha256sum. The size matches." }
			: { verified: true, message: "The container computed the same SHA-256." };
	return { state: "completed", transferredBytes: review.size ?? 10_240, sha256: review.sha256 ?? DOWNLOAD_SHA, verification, finishedAt: FINISHED };
}

function started(id: string, review: ContainerTransferReview): ContainerTransfer {
	return {
		id, target: review.target, direction: review.direction, path: review.path, archive: review.archive, state: "copying",
		transferredBytes: Math.floor((review.size ?? 10_240) / 2), ...(review.size !== undefined && { totalBytes: review.size }), warnings: [], startedAt: STARTED,
	};
}

export interface ContainerTransferEnds {
	held: ContainerTransfer;
	ended: ContainerTransfer;
}
/** The held transfer and its end, for the GPUI fixture. */
export function containerTransferMock(review: ContainerTransferReview, end: ContainerFilesMockState): ContainerTransferEnds {
	const held = started(review.reviewId ?? "", review);
	return { held, ended: { ...held, ...outcome(review, end) } };
}

async function run(reviewId: string | undefined, direction: ContainerTransferRequest["direction"]): Promise<ContainerTransfer> {
	const reviewed = pending;
	pending = null;
	if (!reviewed || reviewed.id !== reviewId || reviewed.review.direction !== direction) {
		throw { kind: "confirmationRequired", message: "Nothing was copied. container file transfer review is missing, superseded, or already used" };
	}
	const { review, id } = reviewed;
	const current = started(id, review);
	transfer = current;
	if (hold) await new Promise<void>((resolve) => { wake = resolve; });
	wake = null;
	hold = false;
	// A cancel meanwhile replaced the transfer.
	if (transfer?.id === id && transfer.state !== "copying") return transfer;
	const ended = { ...current, ...outcome(review, state) };
	transfer = ended;
	if (direction === "upload" && ended.state === "completed") {
		writes += 1;
		const parent = parentOf(review.path);
		if (!review.existing) uploaded.set(parent, [...(uploaded.get(parent) ?? []), file(nameOf(review.path), review.size ?? 0)]);
	}
	return ended;
}

function errorKind(failure: ContainerTransferFailureKind): string {
	switch (failure) {
		case "localFile": return "io";
		case "denied": return "forbidden";
		case "targetChanged": return "liveSessionTargetUnavailable";
		case "helperMissing": return "unsupportedOperation";
		case "connectionLost": return "network";
		default: return "cluster";
	}
}

/** The error that ends the byte stream, as the server route reports it. */
async function download(reviewId: string | undefined): Promise<Blob> {
	const ended = await run(reviewId, "download");
	if (ended.state === "completed") return new Blob(["mock container file\n"]);
	if (!ended.failure) throw { kind: "cancelled", message: "The copy was cancelled." };
	const { kind, message } = ended.failure;
	throw { kind: errorKind(kind), message };
}

interface ContainerFilesArgs {
	request?: object;
	reviewId?: string;
	transferId?: string;
}
// SAFETY: only the typed container file wrappers invoke these commands, with these fields.
const read = (args: MockArgs) => args as ContainerFilesArgs;

export const containerFilesHandlers = {
	// SAFETY: the typed list wrapper sends a complete request.
	list_container_files: (args) => containerFilesMock(read(args).request as ContainerFilesRequest),
	// SAFETY: the typed review wrapper sends a complete request.
	review_container_transfer: (args) => containerTransferReviewMock(read(args).request as ContainerTransferRequest),
	get_container_transfer: (args) => {
		if (!transfer || transfer.id !== read(args).transferId) throw { kind: "notFound", message: "This transfer has not started, or it is no longer listed." };
		return transfer;
	},
	cancel_container_transfer: (args) => {
		if (!transfer || transfer.id !== read(args).transferId || transfer.state !== "copying") return false;
		transfer = { ...transfer, state: "cancelled", finishedAt: FINISHED };
		wake?.();
		return true;
	},
	// The byte routes of `kubecove-server`, which are not commands.
	download_container_file: (args) => download(read(args).reviewId),
	upload_container_file: (args) => run(read(args).reviewId, "upload"),
} satisfies Record<string, MockHandler>;
