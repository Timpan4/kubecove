import { describe, expect, test } from "bun:test";
import type { DefinitionIssue } from "@/lib/gitops-definitions-types";
import { gitopsDefinitionTemplates } from "@/lib/tauri-dev-mock-gitops-definitions";
import { fieldIssues, readForm, writeField } from "./definition-form";

// Failure modes:
// 1. A field edit rewrites or loses text that the user wrote elsewhere.
// 2. A value changes its YAML type, or an emptied reference leaves an invalid object behind.
// 3. A field shows a state that the controller does not see.
// 4. Broken or unusual YAML is edited as if it were understood.
// 5. An issue shows at the wrong field, or stays after the value changed.

const APPLICATION = `# Owned by the platform team
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata: {name: shop, namespace: argocd}
spec:
  project: "platform" # shared
  source:
    repoURL: https://git.example.test/shop.git
    targetRevision: main
  destination:
    namespace: shop
  syncPolicy:
    automated:
      enabled: false
      prune: true
`;

function field(content: string, id: string) {
	const form = readForm(content);
	if (form.state !== "ready") throw new Error(form.reason);
	const found = form.groups.flatMap(({ fields }) => fields).find((item) => item.id === id);
	if (!found) throw new Error(`No field ${id}`);
	return found;
}
const write = (content: string, id: string, value: string | boolean) => writeField(content, field(content, id), value);

describe("definition fields", () => {
	test("an edit changes only its own value", () => {
		expect(write(APPLICATION, "spec.source.targetRevision", "v1.2.0")).toBe(APPLICATION.replace("targetRevision: main", "targetRevision: v1.2.0"));
		expect(write(APPLICATION, "metadata.name", "store")).toBe(APPLICATION.replace("name: shop,", "name: store,"));
	});

	test("text that looks like another type stays text", () => {
		for (const value of ["1.10", "true", "null", "{{tenant}}", "a: b", "# x", "123"]) {
			const next = write(APPLICATION, "spec.source.targetRevision", value);
			expect(field(next, "spec.source.targetRevision").value).toBe(value);
			expect(field(next, "spec.destination.namespace").value).toBe("shop");
			expect(Bun.YAML.parse(next)).toMatchObject({ spec: { source: { targetRevision: value } } });
		}
	});

	test("a new value makes its parents, and an emptied reference removes them", () => {
		const template = gitopsDefinitionTemplates.find(({ id }) => id === "flux-git-kustomization")?.files[0]?.content ?? "";
		const next = write(template, "spec.secretRef.name", "git-access");
		expect(Bun.YAML.parse(next)).toMatchObject({ spec: { secretRef: { name: "git-access" } } });
		expect(Bun.YAML.parse(write(next, "spec.secretRef.name", ""))).toEqual(Bun.YAML.parse(template));
	});

	test("automated sync that is switched off is not shown as on", () => {
		expect(field(APPLICATION, "spec.syncPolicy.automated").checked).toBe(false);
		const on = write(APPLICATION, "spec.syncPolicy.automated", true);
		expect(field(on, "spec.syncPolicy.automated").checked).toBe(true);
		expect(Bun.YAML.parse(on)).toMatchObject({ spec: { syncPolicy: { automated: { prune: true } } } });
	});

	test("YAML that is not understood has no fields and is not rewritten", () => {
		for (const content of ["kind: [", "", `${APPLICATION}---\n${APPLICATION}`, "kind: Secret\n"]) {
			expect(readForm(content).state).toBe("unavailable");
			if (content !== "kind: Secret\n") expect(writeField(content, { path: ["metadata", "name"], type: "text" }, "x")).toBe(content);
		}
	});

	test("several sources are left to the YAML", () => {
		const content = APPLICATION.replace("  source:\n    repoURL: https://git.example.test/shop.git\n    targetRevision: main\n", "  sources:\n    - repoURL: a\n    - repoURL: b\n");
		const form = readForm(content);
		expect(form.state === "ready" && form.groups.flatMap(({ fields }) => fields).some(({ id }) => id.startsWith("spec.source."))).toBe(false);
	});
});

describe("issues at a field", () => {
	const issue = (kind: string, name: string, path: string): DefinitionIssue => ({ severity: "error", message: path, field: path, object: { apiVersion: "argoproj.io/v1alpha1", kind, namespace: "argocd", name } });

	test("an issue of a generated Application belongs to the template", () => {
		const appSet = gitopsDefinitionTemplates.find(({ id }) => id === "argo-application-set")?.files[0]?.content ?? "";
		const found = fieldIssues(appSet, appSet, [issue("Application", "tenant-c", "spec.destination.namespace")]);
		expect([...found.keys()]).toEqual(["spec.template.spec.destination.namespace"]);
	});

	test("an issue of another definition is not shown, and a changed value drops its own", () => {
		const issues = [issue("Application", "shop", "spec.source.targetRevision"), issue("Application", "other", "spec.project")];
		expect([...fieldIssues(APPLICATION, APPLICATION, issues).keys()]).toEqual(["spec.source.targetRevision"]);
		expect(fieldIssues(write(APPLICATION, "spec.source.targetRevision", "v2"), APPLICATION, issues).size).toBe(0);
		expect(fieldIssues(write(APPLICATION, "spec.project", "other"), APPLICATION, issues).size).toBe(1);
	});
});
