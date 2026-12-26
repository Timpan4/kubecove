import { describe, expect, test } from "bun:test";
import type { ManifestFileRole } from "@/lib/manifest-projects-types";
import names from "../../../tests/fixtures/kubernetes/manifest-sensitive-names.json";
import { conceal, concealValue, SENSITIVE_WORDS } from "./conceal";

// The cases of `rust/gpui/src/manifest_projects/conceal.rs`, so both clients hide the same text.
const shown = (path: string, content: string, role?: ManifestFileRole) => conceal(path, content, role).text ?? "withheld";

describe("likely secret values in local files", () => {
	test("a Secret keeps its lines and loses its values", () => {
		const secret = "kind: Secret\nmetadata:\n  name: a\nstringData:\n  token: s3cret\n  pem: |\n    s3cret\n\n    s3cret\ntype: Opaque\n";
		const text = shown("a.yaml", secret);
		expect(text).not.toContain("s3cret");
		// The source opens at a line number, so no line may go.
		expect(text.split("\n").length).toBe(secret.split("\n").length);
		expect(text).toContain("  name: a");
		expect(text).toContain("type: Opaque");
		for (const quoted of [
			'- "kind": "Secret"\n  "data":\n    a: s3cret\n',
			"kind:   'Secret'\ndata: &x\n  a: s3cret\n",
			"kind: Secret\r\ndata:\r\n  a: s3cret\r\n",
			"metadata:\n  annotations:\n    kubectl.kubernetes.io/last-applied-configuration: |\n      s3cret\nkind: Secret\n",
		]) expect(shown("a.yaml", quoted)).not.toContain("s3cret");
	});

	test("a layout that cannot be checked by line is withheld", () => {
		for (const [path, content] of [["a.yaml", "{kind: Secret, data: {a: s3cret}}"], ["a.json", '{"kind": "Secret"}'], ["app.env", "TOKEN=s3cret"], ["ca.txt", "s3cret"], ["values.yaml", "db: {password: s3cret}"]] as const) {
			expect(shown(path, content)).toBe("withheld");
		}
		expect(shown("a.json", '{"kind": "Service"}')).not.toBe("withheld");
	});

	test("values and generator literals are hidden, also in a values file with another name", () => {
		const values = "replicaCount: 3\ndatabase:\n  password: s3cret\nauth:\n  - user: s3cret\nhosts: []\n";
		const text = shown("prod.yaml", values, "helmValues");
		expect(text).not.toContain("s3cret");
		expect(shown("a/values-prod.yaml", values)).toBe(text);
		expect(text).toContain("replicaCount: 3");
		expect(text).toContain("hosts: []");
		const generated = shown("kustomization.yaml", "secretGenerator:\n- name: a\n  literals:\n  - token=s3cret\nresources:\n- a.yaml\n");
		expect(generated).not.toContain("s3cret");
		expect(generated).toContain("- a.yaml");
	});

	test("a value is hidden by the name next to it", () => {
		for (const { text, shown: expected } of names.values) expect(shown("values.yaml", text).trimEnd()).toBe(expected);
	});

	test("text without a secret stays editable", () => {
		expect(conceal("a.yaml", "kind: Service\n")).toEqual({ text: "kind: Service\n", hidden: false });
	});

	test("sensitive names follow the contract shared with Rust", () => {
		expect(SENSITIVE_WORDS).toEqual(names.words);
		const hides = (path: string) => concealValue({ path, left: "a", redacted: false }).redacted;
		expect([...names.words, ...names.hidden].filter((name) => !hides(name))).toEqual([]);
		expect(names.shown.filter(hides)).toEqual([]);
		expect(shown("values.yaml", "sshPassphrase: s3cret\npass_phrase: s3cret\n")).not.toContain("s3cret");
	});

	test("a values comparison hides what the source hides", () => {
		expect(concealValue({ path: "auth.user", left: "s3cret", redacted: false })).toEqual({ path: "auth.user", redacted: true });
		const replicas = { path: "replicaCount", left: "1", right: "3", redacted: false };
		expect(concealValue(replicas)).toEqual(replicas);
	});
});
