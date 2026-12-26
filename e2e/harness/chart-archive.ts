import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { stringify } from "yaml";

export type PackedChart = { name: string; version: string; archive: Buffer; digest: string };

const digestOf = (bytes: Uint8Array | string) => createHash("sha256").update(bytes).digest("hex");
const chartSource = "e2e/fixtures/providers/chart";
const chartName = "lab-app";

/** One ustar entry with no time and no owner, so the same files always give the same archive. */
function tarEntry(name: string, content: Buffer) {
	if (Buffer.byteLength(name) > 100) throw new Error(`the archive path ${name} is too long`);
	const header = Buffer.alloc(512);
	header.write(name, 0);
	header.write("0000644\0" + "0000000\0" + "0000000\0", 100);
	header.write(`${content.length.toString(8).padStart(11, "0")}\0${"0".repeat(11)}\0${" ".repeat(8)}0`, 124);
	header.write("ustar\0" + "00", 257);
	const checksum = header.reduce((total, byte) => total + byte, 0);
	header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148);
	return Buffer.concat([header, content, Buffer.alloc((512 - (content.length % 512)) % 512)]);
}

/** `note` changes the bytes and so the digest, but not the version. */
export async function packChart(version: string, note = ""): Promise<PackedChart> {
	const paths = (await readdir(chartSource, { recursive: true, withFileTypes: true })).filter((entry) => entry.isFile())
		.map((entry) => join(entry.parentPath, entry.name).slice(chartSource.length + 1).replaceAll("\\", "/")).sort();
	const entries = await Promise.all(paths.map(async (path) => {
		const text = (await readFile(join(chartSource, path), "utf8")).replaceAll("\r\n", "\n").replaceAll("__VERSION__", version);
		return tarEntry(`${chartName}/${path}`, Buffer.from(text));
	}));
	if (note) entries.push(tarEntry(`${chartName}/README.md`, Buffer.from(note)));
	const archive = gzipSync(Buffer.concat([...entries, Buffer.alloc(1024)]));
	return { name: chartName, version, archive, digest: digestOf(archive) };
}

/** Relative URLs, because the spec and the controllers reach the repository under different addresses. */
export function repositoryIndex(charts: PackedChart[]) {
	const created = "2000-01-01T00:00:00Z";
	const entries = Object.groupBy(charts, ({ name }) => name);
	return stringify({
		apiVersion: "v1", generated: created,
		entries: Object.fromEntries(Object.entries(entries).map(([name, versions = []]) => [name, versions.map(({ version, digest }) => ({ apiVersion: "v2", name, version, digest, created, urls: [`${name}-${version}.tgz`] }))])),
	});
}

async function put(url: string, body: BodyInit) {
	const { status } = await fetch(url, { method: "PUT", body });
	if (status !== 201) throw new Error(`PUT ${new URL(url).pathname} answered ${status}`);
}

/** Replaces the whole repository `name` on the lab's chart server. */
export async function publishRepository(origin: string, name: string, charts: PackedChart[]) {
	for (const chart of charts) await put(`${origin}/${name}/${chart.name}-${chart.version}.tgz`, new Uint8Array(chart.archive));
	await put(`${origin}/${name}/index.yaml`, repositoryIndex(charts));
}
