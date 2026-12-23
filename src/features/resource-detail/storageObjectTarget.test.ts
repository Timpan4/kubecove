import { describe, expect, test } from "bun:test";
import type { StorageObject } from "@/lib/storage-diagnosis";
import { resources } from "@/lib/tauri-dev-mock-data";
import { isStorageObject } from "./storageObjectTarget";

const summary = resources.find((row) => row.kind === "PersistentVolume");
if (!summary) throw new Error("The mocks have no PersistentVolume");
const object: StorageObject = { apiVersion: "v1", kind: summary.kind, namespace: null, name: summary.name, uid: "pv-uid" };
const details = (uid?: string) => ({ summary, yaml: "", metadata: uid ? { uid } : {} });

describe("objects opened from a storage diagnosis", () => {
	test("a recreated object or one without the diagnosed UID is refused", () => {
		expect(isStorageObject(object, summary.cluster, details("pv-uid"))).toBe(true);
		expect(isStorageObject(object, summary.cluster, details("recreated"))).toBe(false);
		expect(isStorageObject(object, summary.cluster, details())).toBe(false);
	});

	test("the same name in another context is a different object", () => {
		expect(isStorageObject(object, "another-context", details("pv-uid"))).toBe(false);
	});
});
