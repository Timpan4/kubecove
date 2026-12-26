import { afterEach, beforeEach, expect, test } from "bun:test";
import type { ContainerTransfer } from "@/lib/container-files-types";
import { createMockTauriClient, downloadContainerFile, type TauriClient } from "@/lib/tauri";
import { configureContainerFiles, containerFilesHandlers, containerFileWrites } from "@/lib/tauri-dev-mock-container-files";
import { createContainerTransferSession, type TransferSessionState } from "./container-transfer-session";
import type { DownloadDestination } from "./download-destination";

const scope = { target: { clusterContext: "mock-dev", namespace: "payments", podName: "api", podUid: "uid-1", container: "app" } };
const flags = () => new File(["{}\n"], "flags.json");
const settings = () => new File(["replicas: 3\n"], "settings.yaml");

beforeEach(() => configureContainerFiles("base"));
afterEach(() => configureContainerFiles("base"));

interface Overrides {
	upload_container_file?: () => never;
	get_container_transfer?: () => Partial<ContainerTransfer>;
}
/** The mocks with some commands replaced, and what the session did with them. */
function setup(overrides: Overrides = {}, pick?: (client: TauriClient) => DownloadDestination | null) {
	const calls: string[] = [];
	const uploaded: string[] = [];
	const answers = createMockTauriClient({ ...containerFilesHandlers, ...overrides });
	const client: TauriClient = { ...answers, invoke: (command, args) => { calls.push(command); return answers.invoke(command, args); } };
	const saved: string[] = [];
	const destination: DownloadDestination = {
		receive: async (id, signal) => { await downloadContainerFile(client, id, signal); saved.push(id); },
		discard: async () => { saved.push("discarded"); },
	};
	const session = createContainerTransferSession({
		client,
		pickDestination: async () => (pick ? pick(client) : destination),
		onUploaded: (_, directory) => uploaded.push(directory),
		wait: () => new Promise((resolve) => { setTimeout(resolve, 1); }),
	});
	let state: TransferSessionState = { review: null, transfer: null };
	session.subscribe((next) => (state = next));
	return { session, calls, uploaded, saved, state: () => state };
}
const started = async () => { for (let i = 0; i < 5; i++) await new Promise((resolve) => { setTimeout(resolve, 1); }); };
const lost = () => { throw new Error("Failed to fetch"); };

test("an existing file needs its own consent, and the consent is reviewed again", async () => {
	const { session, state, uploaded } = setup();
	await session.reviewUpload(scope, "/app/config", settings());
	expect(state().review?.review?.reviewId).toBeUndefined();
	await session.confirm();
	expect([state().transfer, containerFileWrites()]).toEqual([null, 0]);
	await session.setOverwrite(true);
	await session.setOverwrite(false);
	await session.confirm();
	expect(containerFileWrites()).toBe(0);
	await session.setOverwrite(true);
	await session.confirm();
	expect(state()).toMatchObject({ review: null, transfer: { state: "completed" } });
	expect([containerFileWrites(), uploaded]).toEqual([1, ["/app/config"]]);
});

test("two quick confirmations send one file", async () => {
	const { session, calls } = setup();
	await session.reviewUpload(scope, "/app/config", flags());
	await Promise.all([session.confirm(), session.confirm()]);
	expect(calls.filter((command) => command === "upload_container_file")).toHaveLength(1);
});

test("an upload that lost every answer is unconfirmed and never sent again", async () => {
	const { session, state, calls, uploaded } = setup({ upload_container_file: lost, get_container_transfer: lost });
	await session.reviewUpload(scope, "/app/config", flags());
	await session.confirm();
	expect(state().transfer?.state).toBe("unconfirmed");
	expect(state().transfer?.detail).toContain("may or may not be there");
	await session.confirm();
	expect(calls.filter((command) => command === "upload_container_file")).toHaveLength(1);
	expect(uploaded).toEqual([]);
});

test("a lost upload answer is replaced by the result that the server still has", async () => {
	const states: ContainerTransfer["state"][] = ["copying", "verifying", "completed"];
	const { session, state } = setup({
		upload_container_file: lost,
		get_container_transfer: () => ({ state: states.length > 1 ? states.shift() : states[0], transferredBytes: 3, warnings: [], verification: { verified: true, message: "Same." } }),
	});
	await session.reviewUpload(scope, "/app/config", flags());
	await session.confirm();
	expect(state().transfer).toMatchObject({ state: "completed", detail: "Same." });
});

test("a download that did not arrive is not completed, even if the server finished it", async () => {
	const { session, state } = setup({ get_container_transfer: () => ({ state: "completed", transferredBytes: 9, warnings: [] }) }, () => ({
		receive: () => Promise.reject(new Error("The disk is full.")),
		discard: async () => undefined,
	}));
	await session.reviewDownload(scope, "/app/server.log", "server.log");
	await session.confirm();
	expect(state().transfer).toMatchObject({ state: "failed", detail: "The copy did not arrive complete, so it was not saved. The disk is full." });
});

test("a dismissed destination starts nothing and keeps the review", async () => {
	const { session, state, calls } = setup({}, () => null);
	await session.reviewDownload(scope, "/app/server.log", "server.log");
	await session.confirm();
	expect(state()).toMatchObject({ review: { status: "ready" }, transfer: null });
	expect(calls).toEqual(["review_container_transfer"]);
});

test("leaving the Pod stops a running copy, and the replacement is named", async () => {
	configureContainerFiles("hold");
	const { session, state, calls, uploaded } = setup();
	await session.reviewUpload(scope, "/app/config", flags());
	const copy = session.confirm();
	await started();
	expect(state().transfer).toMatchObject({ state: "copying", transferredBytes: 1 });
	session.leave("The Pod was replaced.");
	await copy;
	expect(state().transfer).toMatchObject({ state: "cancelled", detail: "The Pod was replaced.", stopping: false });
	expect(calls).toContain("cancel_container_transfer");
	expect([containerFileWrites(), uploaded]).toEqual([0, []]);
});

test("leaving while a review is checked starts nothing later", async () => {
	const { session, state } = setup();
	const review = session.reviewUpload(scope, "/app/config", flags());
	session.leave("");
	await review;
	await session.confirm();
	expect([state(), containerFileWrites()]).toEqual([{ review: null, transfer: null }, 0]);
});

test("a second transfer waits for the first", async () => {
	configureContainerFiles("hold");
	const { session, state, calls } = setup();
	await session.reviewDownload(scope, "/app/server.log", "server.log");
	const copy = session.confirm();
	await started();
	await session.reviewDownload(scope, "/etc/hosts", "hosts");
	expect(calls.filter((command) => command === "review_container_transfer")).toHaveLength(1);
	configureContainerFiles("release");
	await copy;
	expect(state().transfer?.state).toBe("completed");
});

test("a file over the limit is refused before it is read", async () => {
	const { session, state, calls } = setup();
	const large = flags();
	Object.defineProperty(large, "size", { value: 512 * 1024 * 1024 + 1 });
	Object.defineProperty(large, "stream", { value: () => { throw new Error("read"); } });
	await session.reviewUpload(scope, "/app/config", large);
	expect(state().review).toMatchObject({ status: "failed", error: "flags.json is larger than the 512 MiB limit." });
	expect(calls).toEqual([]);
});
