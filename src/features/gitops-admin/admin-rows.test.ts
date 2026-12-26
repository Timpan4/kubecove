import { describe, expect, test } from "bun:test";
import { argoAdminInventoryMock, fluxAdminInventoryMock } from "@/lib/tauri-dev-mock-gitops-admin";
import { argoSections, rowLabel } from "./admin-rows";
import { downloadName } from "./flux-export";
import { fluxSections } from "./flux-rows";

const [instance] = argoAdminInventoryMock("mock-dev").instances;
if (!instance) throw new Error("The mock has one instance.");
const labels = (sections: ReturnType<typeof argoSections>, name: string) => sections.find((section) => section.name === name)?.rows.map(rowLabel);

describe("administration rows", () => {
	test("missing data is never shown as absent", () => {
		const [repository] = instance.repositories;
		if (!repository) throw new Error("The mock has a repository.");
		const sections = argoSections({
			...instance,
			repositories: [{ ...repository, dependents: { objects: [], hidden: { message: "More may exist." } } }],
			signIn: { state: "unreadable", types: [] },
			notifications: { state: "notConfigured", services: [], triggers: [], templates: 0 },
		});
		expect(labels(sections, "Repositories")?.[0]).toEndWith("Used by at least 0");
		expect(labels(sections, "Configuration")).toEqual(["Sign-in · Not readable", "Notifications · Not configured"]);

		const flux = fluxAdminInventoryMock("mock-dev");
		const [controller, account, reference] = [flux.controllers[0], flux.impersonation[0], flux.crossNamespace[0]];
		if (!controller || !account || !reference) throw new Error("The mock has Flux rows.");
		const unread = fluxSections({
			...flux,
			controllers: [{ ...controller, crossNamespaceRefsBlocked: undefined }],
			impersonation: [{ ...account, exists: undefined }],
			crossNamespace: [{ ...reference, blocked: undefined }],
		}, String);
		expect(labels(unread, "Controllers")?.[0]).toContain("Cross-namespace references not known");
		expect(labels(unread, "Service accounts")?.[0]).toContain("Not checked");
		expect(labels(unread, "Cross-namespace references")?.[0]).toEndWith("Not known");
	});

	test("failing rows come first and equal names keep separate keys", () => {
		const [repository] = instance.repositories;
		if (!repository) throw new Error("The mock has a repository.");
		const quiet = { ...repository, object: undefined, connection: { state: "working", detail: "" } } as const;
		const [section] = argoSections({ ...instance, repositories: [quiet, quiet, { ...quiet, name: "broken", connection: { state: "failing", detail: "It fails." } }] });
		expect(section?.rows.map(({ name }) => name)).toEqual(["broken", "fixtures", "fixtures"]);
		expect(new Set(section?.rows.map(({ key }) => key)).size).toBe(3);
	});

	test("two exported files never get the same download name", () => {
		const files = ["a/kustomization.yaml", "b/kustomization.yaml", "b/flux.yaml"].map((path) => ({ path, content: "" }));
		expect(files.map(({ path }) => downloadName(path, files))).toEqual(["a-kustomization.yaml", "b-kustomization.yaml", "flux.yaml"]);
	});
});
