import { describe, expect, test } from "bun:test";
import type { ArgoAdminProject } from "@/lib/gitops-admin-types";
import { gitOpsAdminUid, argoAdminInventoryMock } from "@/lib/tauri-dev-mock-gitops-admin";
import type { ResourceSummary } from "@/lib/types";
import { argoSections } from "../admin-rows";
import { buildChange, type ChangeForm, type ChangeInput, credentialSecrets, initialInput, rowChanges, sectionForm } from "./argo-changes";

const [instance] = argoAdminInventoryMock("mock-dev").instances;
if (!instance) throw new Error("The mock has one instance.");
const [project] = instance.projects;
if (!project) throw new Error("The mock has one project.");

const secrets = [{ name: "next", uid: "uid-next" }];
const register = sectionForm("Repositories");
const input = (form: ChangeForm, changed: Partial<ChangeInput>) => ({ ...initialInput(form), ...changed });
const editForm = (live: ArgoAdminProject): ChangeForm => ({ kind: "editProject", section: "Projects", title: "Edit", target: { name: "p", uid: "uid-p" }, project: live });

describe("Argo CD administration changes", () => {
	test("a URL with a credential is refused, and an SSH user is not one", () => {
		const url = (value: string) => buildChange(register, input(register, { name: "shop", url: value }), secrets);
		for (const value of ["https://token@git.example.test/a", "https://user:pass@git.example.test/a", "ssh://git:pass@git.example.test/a", "https://git.example.test/a?access_token=x"]) {
			expect(url(value)).toHaveProperty("error");
		}
		for (const value of ["ssh://git@git.example.test/a", "git@git.example.test:a/b.git", "https://git.example.test/a@v1"]) {
			expect(url(value)).toHaveProperty("change.url", value);
		}
	});

	test("a chosen Secret that has gone never turns into a registration without a credential", () => {
		const gone = input(register, { name: "shop", url: "https://git.example.test/a", credential: "uid-old" });
		expect(buildChange(register, gone, secrets)).toHaveProperty("error");
		const chosen = buildChange(register, { ...gone, credential: "uid-next" }, secrets);
		expect(chosen).toHaveProperty("change.credential", { source: "secret", name: "next", uid: "uid-next" });
	});

	test("the picker offers only Secrets of the namespace that have a UID, and never the target", () => {
		const secret = (name: string, namespace: string, uid?: string): ResourceSummary => ({ kind: "Secret", name, namespace, cluster: "mock-dev", age: "", health: "unknown", ...(uid && { uid }) });
		const rows = [secret("b", "argocd", "uid-b"), secret("a", "argocd", "uid-a"), secret("other", "shop", "uid-c"), secret("unknown", "argocd"), secret("target", "argocd", "uid-t")];
		expect(credentialSecrets(rows, "argocd", { name: "target", uid: "uid-t" })).toEqual([{ name: "a", uid: "uid-a" }, { name: "b", uid: "uid-b" }]);
	});

	test("an edit keeps every unchanged destination entry whole", () => {
		const live = { ...project, destinations: [{ server: "https://a.example.test", name: "a", namespace: "x" }, { name: "two words", namespace: "y" }] };
		const form = editForm(live);
		const kept = initialInput(form);
		expect(buildChange(form, kept, [])).toHaveProperty("change.settings.destinations", live.destinations);
		const added = buildChange(form, { ...kept, destinations: `${kept.destinations}\n* z\nhttps://b.example.test z\nedge z` }, []);
		expect(added).toHaveProperty("change.settings.destinations", [...live.destinations, { server: "*", namespace: "z" }, { server: "https://b.example.test", namespace: "z" }, { name: "edge", namespace: "z" }]);
	});

	test("an edit sends the repositories as they were shown, with the version they came from", () => {
		// The backend matches them to the live entries, which can hold a user that no client gets.
		const live = { ...project, resourceVersion: "57", sourceRepos: ["ssh://git.example.test/team/app", "!https://git.example.test/secret"] };
		const form = editForm(live);
		const result = buildChange(form, { ...initialInput(form), description: "New" }, []);
		expect(result).toHaveProperty("change.settings.sourceRepos", live.sourceRepos);
		expect(result).toHaveProperty("change.resourceVersion", "57");
	});

	test("an edit keeps orphan monitoring as it is", () => {
		const settings = (enabled: boolean, warns: boolean) => {
			const form = editForm({ ...project, orphans: { ...project.orphans, enabled, warns } });
			const result = buildChange(form, initialInput(form), []);
			return "change" in result && result.change.action === "editProject" ? result.change.settings.orphanWarnings : "refused";
		};
		expect([settings(true, true), settings(true, false), settings(false, false)]).toEqual([true, false, undefined]);
	});

	test("a row without an object that is known by its UID has no change", () => {
		const [repositories, destinations] = argoSections(instance);
		const labels = (section: "Repositories" | "Destinations", name: string) => {
			const row = (section === "Repositories" ? repositories : destinations)?.rows.find((item) => item.name === name);
			return row ? rowChanges(instance, section, row.name, row.object).map(({ label }) => label) : null;
		};
		expect(labels("Destinations", "in-cluster")).toEqual([]);
		expect(labels("Repositories", "fixtures")).toEqual(["Rotate credential fixtures", "Remove fixtures"]);
		expect(rowChanges(instance, "Destinations", "edge", { cluster: "mock-dev", kind: "Secret", name: "cluster-edge" })).toEqual([]);
		expect(rowChanges(instance, "Destinations", "edge", { cluster: "mock-dev", kind: "Secret", name: "cluster-edge", uid: gitOpsAdminUid("Secret", "cluster-edge") })).toHaveLength(2);
	});
});
