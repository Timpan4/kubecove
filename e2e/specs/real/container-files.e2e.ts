import { execFile } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { expect } from "@wdio/globals";
import { after, before, beforeEach, describe, it } from "mocha";
import type { ContainerFileTarget, ContainerTransfer, ContainerTransferReview } from "../../../src/lib/container-files-types";
import { cancelContainerTransfer, downloadContainerFile, getContainerTransfer, listContainerFiles, reviewContainerTransfer, uploadContainerFile } from "../../../src/lib/tauri-container-files";
import type { LabObject } from "../../harness/lab-owner";
import { admissionRule, distroless, grant, podObject } from "../../harness/nodes-fixtures";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab, refusal } from "../../harness/recovery-session";

const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");
const bytesOf = async (blob: Blob) => Buffer.from(await blob.arrayBuffer());

/** Any failure counts: a refused start answers with an error, a broken copy cuts the body off. */
async function fails(work: Promise<unknown>) {
	const outcome = await work.then(() => "completed", (error) => `failed: ${String(error)}`);
	expect(outcome).toMatch(/^failed/);
	return outcome;
}

// Issue #883 section 2, ADR 0049.
describe("Container files", function () {
	this.timeout(300_000);
	const namespace = "e2e-files";
	const forbidden = "e2e-files-forbidden";
	/** Larger than every buffer between the container and a client that stops reading. */
	const large = 96 * 1024 * 1024;
	let lab: Lab;
	let box: ContainerFileTarget;
	const client = () => ({ ...lab.client, stream: lab.stream });
	before(async () => {
		lab = await openLab("nodes");
		await lab.create([namespaceObject(namespace), namespaceObject(forbidden)]);
		box = await pod("box");
		await inside(`head -c ${large} /dev/urandom > /data/large.bin`);
	});
	beforeEach(async () => { await inside("find /data -mindepth 1 ! -name large.bin -delete"); });
	after(() => lab?.close());

	async function pod(name: string, place = namespace, image?: string) {
		// Another image keeps its own entrypoint, because it may have no shell.
		await lab.create([podObject({ name, namespace: place, data: {}, image, command: image ? null : undefined })]);
		await lab.kubectl(["wait", "--for=condition=Ready", `pod/${name}`, "-n", place, "--timeout=120s"]);
		const { metadata } = await lab.get<LabObject & { metadata: { uid: string } }>("pod", name, place);
		return { clusterContext: lab.admin, namespace: place, podName: name, podUid: metadata.uid, container: "app" } satisfies ContainerFileTarget;
	}
	/** Reads and prepares the container with kubectl, never through KubeCove. */
	const inside = (script: string, name = "box", place = namespace) => lab.kubectl(["exec", "-i", name, "-n", place, "-c", "app", "--", "sh", "-s"], script);
	const files = async (name = "box") => (await inside("find /data /tmp -type f | sort", name)).split("\n").filter(Boolean);
	/** Everything that runs beside the container's own command and this probe. PID 1 does not reap, so an ended process can stay as a zombie. */
	const helpers = () => inside('for entry in /proc/[0-9]*; do case "$entry" in /proc/1|/proc/$$) continue;; esac; line=; read -r line < "$entry/stat"; case "$line" in ""|*") Z "*) ;; *) echo "$line";; esac; done 2>/dev/null');

	const download = (path: string, target = box) => reviewContainerTransfer(lab.client, { target, direction: "download", path });
	const upload = (path: string, bytes: Buffer, { target = box, overwrite = false } = {}) => reviewContainerTransfer(lab.client, {
		target, direction: "upload", path, overwrite, source: { fileName: "picked.bin", size: bytes.length, sha256: sha256(bytes) },
	});
	function idOf({ reviewId, warnings }: ContainerTransferReview) {
		if (!reviewId) throw new Error(`the transfer cannot be confirmed: ${warnings.join("; ")}`);
		return reviewId;
	}
	const reached = (id: string, done: (transfer: ContainerTransfer) => boolean) => eventually("the transfer to get there", async () => {
		const transfer = await getContainerTransfer(lab.client, id);
		return done(transfer) ? transfer : undefined;
	}, 60_000, 250);
	const over = ({ state }: ContainerTransfer) => state !== "copying" && state !== "verifying";
	const moving = ({ state, transferredBytes }: ContainerTransfer) => state === "copying" && transferredBytes > 0;
	/** Nothing of a broken copy may stay: no partial file and no helper process. */
	const clean = (expected: string[]) => eventually("the container to be clean", async () => {
		expect(await files()).toEqual(expected);
		expect(await helpers()).toBe("");
		return true;
	}, 30_000);

	it("downloads the exact bytes, also under an awkward name", async () => {
		const name = "-odd 'name' $(id).bin";
		await inside(`cd /data && head -c 3000001 /dev/urandom > "./-odd 'name' \\$(id).bin" && : > empty`);
		const { entries } = await listContainerFiles(lab.client, { target: box, path: "/data" });
		expect(entries.map((entry) => entry.name).sort()).toEqual([name, "empty", "large.bin"].sort());
		for (const [file, size] of [[name, 3_000_001], ["empty", 0]] as const) {
			const id = idOf(await download(`/data/${file}`));
			const bytes = await bytesOf(await downloadContainerFile(client(), id));
			expect(bytes.length).toBe(size);
			const [expected] = (await inside(`cd /data && sha256sum < './${file.replaceAll("'", "'\\''")}'`)).split(" ");
			expect(sha256(bytes)).toBe(expected);
			expect(await getContainerTransfer(lab.client, id)).toMatchObject({ state: "completed", sha256: expected, verification: { verified: true } });
			await fails(downloadContainerFile(client(), id));
		}
	});

	it("uploads the exact bytes once and leaves no temporary file", async () => {
		const bytes = randomBytes(3_000_001);
		const review = await upload("/data/new.bin", bytes);
		expect(await files()).toEqual(["/data/large.bin"]);
		const id = idOf(review);
		expect(await uploadContainerFile(client(), id, new Blob([bytes]))).toMatchObject({ state: "completed", verification: { verified: true } });
		expect((await inside("sha256sum < /data/new.bin")).split(" ")[0]).toBe(sha256(bytes));
		await fails(uploadContainerFile(client(), id, new Blob([bytes])));
		await clean(["/data/large.bin", "/data/new.bin"]);
	});

	it("replaces a file only after consent", async () => {
		await inside("printf old > /data/kept.txt");
		const bytes = Buffer.from("new");
		const review = await upload("/data/kept.txt", bytes);
		expect(review.reviewId).toBeUndefined();
		expect(review.existing?.size).toBe(3);
		expect(await inside("cat /data/kept.txt")).toBe("old");
		await uploadContainerFile(client(), idOf(await upload("/data/kept.txt", bytes, { overwrite: true })), new Blob([bytes]));
		expect(await inside("cat /data/kept.txt")).toBe("new");
	});

	it("downloads a directory as an archive with the same content", async () => {
		await inside("mkdir -p /data/tree/deep && printf one > /data/tree/one.txt && printf two > /data/tree/deep/two.txt");
		const review = await download("/data/tree");
		expect(review.archive).toBe(true);
		const root = await mkdtemp(join(tmpdir(), "kubecove-archive-"));
		try {
			await writeFile(join(root, "tree.tar"), await bytesOf(await downloadContainerFile(client(), idOf(review))));
			await promisify(execFile)("tar", ["-xf", "tree.tar"], { cwd: root });
			expect(await readFile(join(root, "tree/one.txt"), "utf8")).toBe("one");
			expect(await readFile(join(root, "tree/deep/two.txt"), "utf8")).toBe("two");
		} finally { await rm(root, { recursive: true, force: true }); }
	});

	it("does not follow a symbolic link and refuses a relative path", async () => {
		await inside("ln -s /etc/passwd /data/link");
		await refusal(download("/data/link"));
		await refusal(upload("/data/link", Buffer.from("x"), { overwrite: true }));
		await refusal(download("data/large.bin"));
		expect(await inside("readlink /data/link")).toBe("/etc/passwd");
	});

	it("refuses bytes that are not the reviewed ones", async () => {
		const reviewed = randomBytes(1_000_000);
		const other = Buffer.from(reviewed);
		other[500_000] ^= 1;
		const id = idOf(await upload("/data/wrong.bin", reviewed));
		await uploadContainerFile(client(), id, new Blob([other])).catch(() => {});
		expect(await reached(id, over)).toMatchObject({ state: "failed", failure: { kind: "fileChanged" } });
		await clean(["/data/large.bin"]);
	});

	it("downloads a file that grew after the review as it is now", async () => {
		await inside("printf before > /data/growing.txt");
		const id = idOf(await download("/data/growing.txt"));
		await inside("printf ' and after' >> /data/growing.txt");
		const bytes = await bytesOf(await downloadContainerFile(client(), id));
		expect(bytes.toString()).toBe("before and after");
		expect(await getContainerTransfer(lab.client, id)).toMatchObject({ state: "completed", sha256: sha256(bytes), verification: { verified: true } });
	});

	it("does not follow a link that took the place of the reviewed file", async () => {
		await inside("printf before > /data/changing.txt");
		const id = idOf(await download("/data/changing.txt"));
		await inside("ln -sf /etc/passwd /data/changing.txt");
		await fails(downloadContainerFile(client(), id));
		expect(await getContainerTransfer(lab.client, id)).toMatchObject({ state: "failed", failure: { kind: "fileChanged" } });
	});

	it("cancels a download in the middle and ends the helper", async () => {
		const id = idOf(await download("/data/large.bin"));
		// Nobody reads the body, so the copy cannot finish before the cancellation.
		const response = await lab.stream(`/api/v1/container-files/${id}/download`);
		await reached(id, moving);
		expect(await cancelContainerTransfer(lab.client, id)).toBe(true);
		await fails(response.arrayBuffer());
		expect((await reached(id, over)).state).toBe("cancelled");
		expect(await cancelContainerTransfer(lab.client, id)).toBe(false);
		await clean(["/data/large.bin"]);
	});

	const partial = randomBytes(8 * 1024 * 1024);
	const startUpload = async (path: string) => {
		const id = idOf(await upload(path, partial));
		const abandon = lab.stalledUpload(`/api/v1/container-files/${id}/upload`, partial, partial.length / 2);
		await reached(id, moving);
		return { id, abandon };
	};

	it("cancels an upload in the middle and removes the partial file", async () => {
		const { id, abandon } = await startUpload("/data/cancelled.bin");
		try {
			expect(await cancelContainerTransfer(lab.client, id)).toBe(true);
			expect((await reached(id, over)).state).toBe("cancelled");
			await clean(["/data/large.bin"]);
		} finally { abandon(); }
	});

	it("removes the partial file when the connection breaks", async () => {
		const { id, abandon } = await startUpload("/data/dropped.bin");
		abandon();
		expect(["failed", "cancelled"]).toContain((await reached(id, over)).state);
		await clean(["/data/large.bin"]);
	});

	it("removes the partial file when the session ends", async () => {
		const other = await lab.openSession();
		const { reviewId } = await reviewContainerTransfer(other.client, { target: box, direction: "upload", path: "/data/ended.bin", source: { fileName: "picked.bin", size: partial.length, sha256: sha256(partial) } });
		if (!reviewId) throw new Error("the upload cannot be confirmed");
		const abandon = other.stalledUpload(`/api/v1/container-files/${reviewId}/upload`, partial, partial.length / 2);
		try {
			await eventually("the upload to run", async () => moving(await getContainerTransfer(other.client, reviewId)) || undefined, 60_000, 250);
			await other.end();
			await clean(["/data/large.bin"]);
		} finally { abandon(); }
	});

	it("says that a distroless container has no file tools", async () => {
		const bare = await pod("bare", namespace, distroless);
		expect(await refusal(listContainerFiles(lab.client, { target: bare, path: "/" }))).toMatch(/has no ls\. Use a debug container/);
		expect(await refusal(download("/pause", bare))).toMatch(/has no stat\. Use a debug container/);
		expect(await refusal(upload("/data/new.bin", Buffer.from("x"), { target: bare }))).toMatch(/has no tar\. Use a debug container/);
	});

	it("refuses an account without exec, also when it lost it after the review", async () => {
		await inside("printf private > /data/private.txt");
		const theirs = { ...box, clusterContext: lab.restricted };
		expect(await refusal(listContainerFiles(lab.client, { target: theirs, path: "/data" }))).toMatch(/denied|forbidden|permission/i);
		await refusal(download("/data/private.txt", theirs));

		const revoke = await grant(lab, "files-exec", namespace, { group: "", resource: "pods/exec", verbs: ["create", "get"] });
		const downloadId = idOf(await download("/data/private.txt", theirs));
		await revoke();
		await fails(downloadContainerFile(client(), downloadId));
		const again = await grant(lab, "files-exec-again", namespace, { group: "", resource: "pods/exec", verbs: ["create", "get"] });
		const bytes = Buffer.from("x");
		const uploadId = idOf(await upload("/data/denied.txt", bytes, { target: theirs }));
		await again();
		await uploadContainerFile(client(), uploadId, new Blob([bytes])).catch(() => {});
		await clean(["/data/large.bin", "/data/private.txt"]);
	});

	it("reports what admission refuses", async () => {
		const guarded = await pod("guarded", forbidden);
		await lab.create(admissionRule("e2e-no-exec", forbidden, { resource: "pods/exec", operation: "CONNECT", message: "the lab forbids exec here" }));
		await eventually("the admission rule to apply", async () => {
			try { await inside("true", "guarded", forbidden); } catch (error) { return String(error).includes("the lab forbids") || undefined; }
			return undefined;
		});
		await refusal(listContainerFiles(lab.client, { target: guarded, path: "/data" }));
		await refusal(upload("/data/new.bin", Buffer.from("x"), { target: guarded }));
	});

	it("does not touch a Pod that took over the reviewed name", async () => {
		const old = await pod("replaced");
		const bytes = Buffer.from("for the old Pod");
		const id = idOf(await upload("/data/new.txt", bytes, { target: old }));
		await lab.remove({ kind: "pod", name: "replaced", namespace });
		await pod("replaced");
		await uploadContainerFile(client(), id, new Blob([bytes])).catch(() => {});
		const state = await getContainerTransfer(lab.client, id).then((transfer) => transfer.state, () => "not started");
		expect(["failed", "not started"]).toContain(state);
		await refusal(listContainerFiles(lab.client, { target: old, path: "/data" }));
		expect(await files("replaced")).toEqual([]);
	});
});
