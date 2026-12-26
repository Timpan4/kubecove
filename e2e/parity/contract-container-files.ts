import { CONTAINER_FILE_STATES } from "../../src/lib/tauri-dev-mock-container-files";
import { boolean, count, noPayload, oneOf, plainString, string, strings, type StepParsers, withOptional } from "./contract-values";

/** Steps in the "Container files" section of an open Pod. */
export const containerFilesSteps = {
	/** Scripts the container, before or after a review. `release` lets a held transfer finish. */
	configureContainerFiles: (item) => ({ state: oneOf(CONTAINER_FILE_STATES, item.state, "a container files state") }),
	/** How many uploads put a file in place since the last setup. */
	expectContainerWrites: (item) => ({ count: count(item.count) }),
	/** Presses "Browse files", which reads `/`. Nothing is read from the container before it. */
	openContainerFiles: noPayload,
	/** Types into the path field and presses Enter. */
	openContainerPath: (item) => ({ path: string(item.path) }),
	/** Opens a directory row, or `..`. */
	openContainerDirectory: (item) => ({ name: string(item.name) }),
	/** Every row in order as `name: Type`. An empty directory has none and shows its own text. */
	expectContainerFiles: (item) => ({ container: string(item.container), path: string(item.path), entries: strings(item.entries, true) }),
	expectContainerFilesError: (item) => ({ title: string(item.title), text: string(item.text) }),
	/** Whether the row offers Download. A symbolic link and a special file do not. */
	expectContainerFileDownload: (item) => ({ name: string(item.name), shown: boolean(item.shown) }),
	reviewContainerDownload: (item) => ({ name: string(item.name) }),
	/** Picks a local file with this content for the directory that is open. */
	reviewContainerUpload: (item) => ({ fileName: string(item.fileName), content: plainString(item.content) }),
	expectContainerTransferReview: (item) => ({
		title: string(item.title), context: string(item.context), effect: string(item.effect), warnings: strings(item.warnings, true), enabled: boolean(item.enabled),
	}),
	/** One fact of the review as `Label: value`. */
	expectContainerTransferFact: (item) => ({ fact: string(item.fact) }),
	/** Selects "Replace the existing file", which reviews the upload again. */
	allowContainerOverwrite: noPayload,
	/** Confirms the open review. A desktop download then goes to the destination the fixture picked. */
	confirmContainerTransfer: (item) => ({ label: oneOf(["Download", "Upload", "Upload and replace"], item.label, "a transfer action") }),
	closeContainerTransferReview: noPayload,
	expectContainerTransferReviewError: (item) => ({ text: string(item.text) }),
	/** `detail` is the verification of a completed copy or the reason of any other end. */
	expectContainerTransfer: (item) => withOptional(
		{ title: string(item.title), status: string(item.status) },
		{ detail: item.detail === undefined ? undefined : string(item.detail) },
	),
	cancelContainerTransfer: noPayload,
} satisfies StepParsers;
