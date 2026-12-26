import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { containerUploadSource, Sha256 } from "./container-upload-source";

test("the digest matches at every padding boundary and chunk split", () => {
	for (const size of [0, 1, 55, 56, 63, 64, 65, 119, 120, 1000]) {
		const bytes = Uint8Array.from({ length: size }, (_, index) => (index * 31) % 256);
		const expected = createHash("sha256").update(bytes).digest("hex");
		for (const step of [1, 7, 64, 1000]) {
			const hash = new Sha256();
			for (let offset = 0; offset < size; offset += step) hash.update(bytes.subarray(offset, offset + step));
			expect(hash.hex()).toBe(expected);
		}
	}
});

test("a picked file is described by its name, size and digest", async () => {
	const file = new File(["replicas: 3\n"], "settings.yaml");
	expect(await containerUploadSource(file)).toEqual({
		fileName: "settings.yaml", size: 12, sha256: createHash("sha256").update("replicas: 3\n").digest("hex"),
	});
});
