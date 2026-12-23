import { describe, expect, test } from "bun:test";
import type { DeliveryObjectRef, DeliveryTrace } from "@/lib/delivery-types";
import { deliveryTraceMock } from "@/lib/tauri-dev-mock-delivery";
import type { ResourceSummary } from "@/lib/types";
import { deliveryObjectResource, deliveryTarget } from "./delivery-objects";
import { deliverySummary, deliveryView, shortHashes, zonedTimestamp } from "./delivery-trace";

const row = (fields: Partial<ResourceSummary>): ResourceSummary =>
	({ kind: "Pod", cluster: "a", name: "web", namespace: "shop", age: "", health: "unknown", ...fields });
const trace = (kind: string, namespace: string, name: string): DeliveryTrace =>
	deliveryTraceMock({ clusterContext: "mock-dev", target: { role: "workload", kind, namespace, name } });

describe("delivery target", () => {
	test("a kind of another API group is not traced as the controller it shares a name with", () => {
		const release = { kind: "HelmRelease", dynamic: true };
		expect(deliveryTarget(row({ ...release, apiVersion: "helm.toolkit.fluxcd.io/v2" }), "u1")).toMatchObject({ role: "controller", uid: "u1" });
		expect(deliveryTarget(row({ ...release, apiVersion: "helm.example.test/v2" }), "u1")).toBeNull();
		expect(deliveryTarget(row({ kind: "Deployment", apiVersion: "example.test/v1", dynamic: true }), undefined)).toBeNull();
		expect(deliveryTarget(row({ kind: "Service" }), undefined)).toBeNull();
	});
});

describe("delivery navigation", () => {
	const project: DeliveryObjectRef = { cluster: "a", apiVersion: "argoproj.io/v1alpha1", kind: "AppProject", namespace: "argocd", name: "default", uid: "u2" };

	test("a reference opens the exact context, API group and UID", () => {
		expect(deliveryObjectResource(project)).toMatchObject({ cluster: "a", apiVersion: "argoproj.io/v1alpha1", plural: "appprojects", namespace: "argocd", uid: "u2", dynamic: true });
		expect(deliveryObjectResource({ ...project, apiVersion: "example.test/v1" })).toBeNull();
		expect(deliveryObjectResource({ ...project, apiVersion: undefined })).toBeNull();
		expect(deliveryObjectResource({ ...project, apiVersion: undefined, kind: "Job" })).toBeNull();
		expect(deliveryObjectResource({ ...project, apiVersion: "batch/v1", kind: "Job" })).not.toBeNull();
	});

	test("an unverified destination's workloads are named but never opened", () => {
		const remote = trace("Application", "argocd", "platform-ingress");
		const manages = () => deliveryView(remote, "utc").sections.flatMap((section) => section.facts).find((fact) => fact.label === "Manages");
		expect(manages()?.value).toBe("Deployment traefik/traefik");
		expect(manages()?.open).toBeUndefined();
		remote.controllers[0].destination.state = "sameCluster";
		expect(manages()?.open?.resource).toMatchObject({ kind: "Deployment", cluster: "mock-dev" });
	});
});

describe("delivery view", () => {
	test("a configured hold and a failure have different titles", () => {
		expect(deliveryView(trace("Deployment", "payments", "payments-api"), "utc").blockers[0]).toMatchObject({
			title: "Held on purpose · sync window",
			inspectLabel: "Inspect AppProject argocd/default",
			nextEligibleAt: "2026-06-29 18:00 UTC",
		});
		expect(deliveryView(trace("Deployment", "operations", "operations"), "utc").blockers[0].title).toBe("Rollout failed");
	});

	test("a blocker that stops nothing known is listed without claiming a hold or an error", () => {
		const release = trace("HelmRelease", "flux-system", "metrics-gateway");
		const blocker = () => deliveryView(release, "utc").blockers[0];
		expect(blocker()).toMatchObject({ title: "Suspended", neutral: true, note: "No change is known to wait for this." });
		Object.assign(release.controllers[0].blockers[0], { kind: "source", intentional: false });
		release.controllers[0].state = "unverified";
		expect(blocker()).toMatchObject({ title: "Source", neutral: true });
		release.controllers[0].state = "blocked";
		expect(blocker()).toMatchObject({ title: "Blocked by a source", neutral: false, note: undefined });
	});

	test("a finished controller does not read as a delivered change while the rollout fails", () => {
		const failed = deliveryView(trace("Deployment", "operations", "operations"), "utc");
		expect(failed.blockers[0].neutral).toBe(false);
		expect(failed.sections[1].badge).toEqual({ label: "Reports delivered", tone: "neutral" });
	});

	test("competing claims come first and open each claimant, and the summary leaves the cause to its blocker", () => {
		const conflict = deliveryView(trace("Deployment", "platform", "metrics-gateway"), "utc");
		expect(conflict.sections[0].title).toBe("Competing claims");
		expect(conflict.sections[0].facts.map((fact) => fact.open?.resource.name)).toEqual(["platform-metrics", "platform"]);
		const held = trace("Deployment", "payments", "payments-api");
		expect(held.summary).toContain(held.controllers[0].blockers[0].message);
		expect(deliverySummary(held)).not.toContain(held.controllers[0].blockers[0].message);
	});

	test("the next object keeps its name when it lives in a cluster that cannot be opened", () => {
		const failed = trace("Application", "argocd", "shop");
		const [app] = failed.controllers;
		app.blockers[0].inspect = { cluster: "mock-dev", apiVersion: "batch/v1", kind: "Job", namespace: "payments", name: "migrate" };
		const blocker = () => deliveryView(failed, "utc").blockers[0];
		expect(blocker().inspect).toMatchObject({ kind: "Job", apiVersion: "batch/v1" });
		app.destination.state = "unverified";
		expect(blocker()).toMatchObject({ inspect: null, inspectLabel: "Inspect Job payments/migrate" });
	});

	test("a parent shows once, with the object it is the parent of", () => {
		const { sections } = deliveryView(trace("Deployment", "tenant-catalog", "catalog"), "utc");
		const parents = sections.find((section) => section.title === "Parents of Application argocd/tenant-catalog");
		expect(parents?.facts.map(({ label, value }) => `${label}: ${value}`)).toEqual([
			"Generated by: ApplicationSet argocd/tenants",
			"Generators: matrix, list, git",
			"Direct edit: Reset automatically",
			'Exempt fields: /spec/source/targetRevision, metadata.annotations["example.test/owner"]',
			"Managed by: Application argocd/root-application",
			"Direct edit: Reset automatically",
		]);
		expect(parents?.facts[4].note).toBe("Parent of ApplicationSet argocd/tenants. The parent reports it by name.");
		// The Application's own claim names the same parent.
		expect(sections[1].facts.filter((fact) => fact.label === "Managed by")).toEqual([]);
	});

	test("a values file without one matching source is not credited to any", () => {
		const storage = trace("Application", "argocd", "platform-storage");
		const source = (index: number) => deliveryView(storage, "utc").sections[0].facts.find((fact) => fact.label === `Source ${index}`);
		expect(source(1)?.note).toBe("Renders manifests. Reads $values/storage/production.yaml from source 2.");
		expect(source(2)?.note).toBe("Renders nothing. Only holds files for other sources as $values.");
		delete storage.controllers[0].lineage?.sourceRoles[0].valuesFrom[0].sourceIndex;
		expect(source(1)?.note).toContain("no single source has that name");
	});

	test("Pods with the same image but another digest or state stay apart", () => {
		const held = structuredClone(trace("Deployment", "payments", "payments-api"));
		const images = () => deliveryView(held, "utc").sections[0].facts.filter((fact) => fact.label === "app");
		expect(images().map((fact) => fact.note)).toEqual([expect.stringMatching(/^Container ready in 2 Pods\. Digest sha256:4e1f/)]);
		const [, second] = held.workloads[0].pods;
		second.containers = second.containers.map((container) => ({ ...container, imageId: undefined }));
		expect(images().map((fact) => fact.note)).toEqual([expect.stringMatching(/^Container ready in 1 Pod\. Digest sha256:/), "Container ready in 1 Pod. Digest not reported."]);
	});

	// Failure modes: a ready container beside a crashing one reads as a ready Pod;
	// an init container's evidence names a field that does not hold it.
	test("a container's state is not the Pod's, and an init container names its own status field", () => {
		const held = structuredClone(trace("Deployment", "payments", "payments-api"));
		held.workloads[0].pods = held.workloads[0].pods.slice(0, 1).map((pod) => ({ ...pod, ready: false, containers: [
			{ name: "app", image: "a:1", reportedImage: "a:1", ready: true },
			{ name: "app", init: true, image: "a:1", reportedImage: "a:1", ready: false, reason: "ImagePullBackOff" },
		] }));
		const [app, init] = deliveryView(held, "utc").sections[0].facts;
		expect(app).toMatchObject({ note: "Container ready in 1 Pod. Digest not reported.", evidence: [expect.stringMatching(/ · status\.containerStatuses\[app\]$/)] });
		expect(init).toMatchObject({ note: "Init container not ready in 1 Pod, ImagePullBackOff. Digest not reported.", evidence: [expect.stringMatching(/ · status\.initContainerStatuses\[app\]$/)] });
	});

	// Failure mode: after an in-place edit the Pod spec's image is shown as running, with the digest
	// of the image that still runs.
	test("a running image is the reported one, and a spec image reads as declared", () => {
		const held = structuredClone(trace("Deployment", "payments", "payments-api"));
		const [first] = held.workloads[0].pods;
		held.workloads[0].pods = [
			{ ...first, containers: [{ name: "app", image: "web:2", reportedImage: "web:1", ready: true }] },
			{ ...first, containers: [{ name: "app", image: "web:1", reportedImage: "web:1", ready: true }] },
			{ ...first, containers: [{ name: "app", image: "web:1", ready: false }] },
			{ ...first, containers: [{ name: "app", image: "web:1", reportedImage: "sha256:0123", ready: false }] },
		];
		const [running, declared, ...others] = deliveryView(held, "utc").sections[0].facts.filter((fact) => fact.label === "app");
		expect(others).toEqual([]);
		expect(running).toMatchObject({ value: "web:1", note: "Container ready in 2 Pods. Digest not reported." });
		expect(running.evidence).toHaveLength(1);
		expect(declared).toMatchObject({ value: "web:1", note: "Container not ready in 2 Pods. Image name declared, not reported. Digest not reported." });
		expect(declared.evidence?.[0]).toMatch(/^Declared · Pod .* · spec\.containers\[app\]$/);
	});

	test("hashes are cut to a short form that can still be copied in full", () => {
		const facts = deliveryView(trace("Kustomization", "flux-system", "infrastructure"), "utc").sections[0].facts;
		expect(facts[1]).toMatchObject({ value: "main@sha1:82ca371d", copyValue: { label: "revision", value: "main@sha1:82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5" } });
		expect(facts[0]).toMatchObject({ value: "main", copyValue: undefined });
		const commit = "82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
		expect(shortHashes(`feature/x/${commit}, then sha256:${"4e1f9ac2".repeat(8)}.`)).toBe("feature/x/82ca371d, then sha256:4e1f9ac24e1f.");
		for (const name of [`ConfigMap shop/cache-${"a".repeat(41)}`, `cache-${commit}`, "a".repeat(41)]) expect(shortHashes(name)).toBe(name);
	});

	test("an unread Pod list is not reported as no Pods, and controller gaps are kept", () => {
		const denied = deliveryView(trace("Deployment", "tenant-catalog", "catalog"), "utc");
		expect(denied.sections[0].note).toContain("could not be read");
		expect(denied.gaps[0]).toMatchObject({ reason: "Access denied", object: "Deployment tenant-catalog/catalog" });
		expect(deliveryView(trace("Deployment", "platform", "metrics-gateway"), "utc").gaps[0].reason).toBe("Incomplete");
	});
});

test("a local time names its offset", () => {
	const text = zonedTimestamp("2026-06-29T18:00:00Z", "local");
	expect(text).toMatch(/ UTC[+-]\d\d:\d\d$/);
	expect(new Date(text.replace(" UTC", "").replace(" ", "T")).toISOString()).toBe("2026-06-29T18:00:00.000Z");
});
