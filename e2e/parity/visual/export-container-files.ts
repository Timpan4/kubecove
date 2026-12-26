import type { ContainerFileTarget, ContainerTransferRequest } from "../../../src/lib/container-files-types";
import { isAppError } from "../../../src/lib/tauri";
import { configureContainerFiles, CONTAINER_FILE_STATES, containerFilesMock, containerTransferMock, containerTransferReviewMock } from "../../../src/lib/tauri-dev-mock-container-files";
import type { AppError } from "../../../src/lib/types";

const PATHS = ["/", "/app", "/app/config", "/etc", "/etc/credentials", "/mnt", "/mnt/node/logs", "/tmp", "/proc/1", "/proc/1/root/app", "/missing", "../etc"];
const digest = (content: string) => new Bun.CryptoHasher("sha256").update(content).digest("hex");
const upload = (fileName: string, content: string, { overwrite = false, directory = "/app/config" } = {}) => ({
	direction: "upload" as const, path: `${directory}/${fileName}`, overwrite,
	source: { fileName, size: content.length, sha256: digest(content) },
});
/** The transfers the scenarios review. The GPUI fixture finds one by direction, path and overwrite. */
const TRANSFERS: Pick<ContainerTransferRequest, "direction" | "path" | "source" | "overwrite">[] = [
	...["/app/server.log", "/app/config", "/app/core.dump", "/etc/credentials/password", "/etc", "/mnt/node", "/mnt/node/logs/kubelet.log", "/proc/1/environ", "/proc/1/root/app/server.log"].map((path) => ({ direction: "download" as const, path })),
	upload("flags.json", "{}\n"),
	upload("settings.yaml", "replicas: 3\n"),
	upload("settings.yaml", "replicas: 3\n", { overwrite: true }),
	upload("flags.json", "{}\n", { directory: "/mnt/node/logs" }),
	upload("flags.json", "{}\n", { directory: "/proc/1/root/app" }),
];

function settle<T>(read: () => T): { ok: T } | { error: AppError } {
	try {
		return { ok: read() };
	} catch (error) {
		if (!isAppError(error)) throw error;
		return { error };
	}
}

/**
 * Fixture for the GPUI driver. Reviewed container file transfer (ADR 0049). `unreachable` holds the
 * answer to every read in the states that reach no container. `ends` says how each review ends by state.
 */
export function exportContainerFiles(clusterContext: string) {
	const target: ContainerFileTarget = { clusterContext, namespace: "payments", podName: "payments-api-7d9c9b7f8d-k2r9p", podUid: "mock-uid-1", container: "app" };
	configureContainerFiles("base");
	const listings = PATHS.map((path) => ({ path, result: settle(() => containerFilesMock({ target, path })) }));
	const transfers = TRANSFERS.map((transfer) => {
		const request = { ...transfer, target };
		const review = settle(() => containerTransferReviewMock(request));
		const ends = "ok" in review && review.ok.reviewId
			? CONTAINER_FILE_STATES.filter((state) => state !== "hold" && state !== "release").map((state) => ({ state, ...containerTransferMock(review.ok, state) }))
			: [];
		return { request, review, ends };
	});
	const unreachable = (["helper-missing", "denied", "pod-replaced"] as const).map((state) => {
		configureContainerFiles(state);
		return { state, result: settle(() => containerFilesMock({ target, path: "/" })) };
	});
	configureContainerFiles("base");
	return { listings, unreachable, transfers };
}
