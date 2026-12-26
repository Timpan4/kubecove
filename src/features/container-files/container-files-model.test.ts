import { expect, test } from "bun:test";
import { childPath, formatSize, parentPath, transferStatus } from "./container-files-model";

test("sizes round to the unit they are shown in", () => {
	expect([0, 512, 1024, 1536, 10_189, 18_432, 1_048_525, 2_516_582, 512 * 1024 ** 2].map(formatSize))
		.toEqual(["0 B", "512 B", "1 KiB", "1.5 KiB", "10 KiB", "18 KiB", "1 MiB", "2.4 MiB", "512 MiB"]);
});

test("progress has no percentage without a total", () => {
	expect(transferStatus({ state: "copying", transferredBytes: 5, totalBytes: 10 })).toBe("Copying, 50%");
	expect(transferStatus({ state: "copying", transferredBytes: 10_240 })).toBe("Copying, 10 KiB");
	expect(transferStatus({ state: "copying", transferredBytes: 0, totalBytes: 0 })).toBe("Copying, 0 B");
});

test("paths join and split at the root", () => {
	expect([childPath("/", "app"), childPath("/app", "a b")]).toEqual(["/app", "/app/a b"]);
	expect([parentPath("/app"), parentPath("/app/config")]).toEqual(["/", "/app"]);
});
