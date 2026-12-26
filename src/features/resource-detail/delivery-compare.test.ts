import { describe, expect, test } from "bun:test";
import type { DeliveryTrace } from "@/lib/delivery-types";
import { deliveryTraceMock } from "@/lib/tauri-dev-mock-delivery";
import type { ResourceSummary } from "@/lib/types";
import { compareDelivery, deliverySideFailure, deliverySideRead, type DeliverySideRead } from "./delivery-compare";

const PRODUCTION = "mock-dev";
const STAGING = "admin@solid-k8s";

function row(cluster: string, namespace: string, name: string, uid?: string): ResourceSummary {
	return { cluster, kind: "Deployment", namespace, name, uid, apiVersion: "apps/v1", age: "", health: "unknown" };
}

function trace({ cluster, namespace, name, uid }: ResourceSummary): DeliveryTrace {
	return structuredClone(deliveryTraceMock({ clusterContext: cluster, target: { role: "workload", kind: "Deployment", apiVersion: "apps/v1", namespace: namespace ?? undefined, name, uid } }));
}

type Change = (trace: DeliveryTrace) => void;

/** Compares one workload in both contexts after changing either trace. */
function compare(namespace: string, name: string, changeLeft: Change = () => {}, changeRight: Change = () => {}) {
	const [left, right] = [row(PRODUCTION, namespace, name, "left"), row(STAGING, namespace, name, "right")];
	const [a, b] = [trace(left), trace(right)];
	changeLeft(a);
	changeRight(b);
	return compareDelivery({ row: left, read: { kind: "read", trace: a } }, { row: right, read: { kind: "read", trace: b } }, "utc");
}
const payments = (left?: Change, right?: Change) => compare("payments", "payments-api", left, right);
const setRevision = (role: string, value: string): Change => (trace) => {
	for (const revision of trace.controllers[0].revisions) if (revision.role === role) revision.value = value;
};
const setSource = (label: string): Change => (trace) => { trace.controllers[0].sources[0].label = label; };

describe("what each side runs", () => {
	test("names both contexts and each container's image", () => {
		expect(payments().images).toEqual({
			headline: "mock-dev and admin@solid-k8s run different images.",
			lines: [
				"app: mock-dev runs example/payments-api:4.2.0; admin@solid-k8s runs example/payments-api:4.3.0.",
				"sidecar: mock-dev runs example/sidecar:1.8.3; admin@solid-k8s runs example/sidecar:1.8.3.",
			],
		});
	});

	const sameImages: Change = (staging) => { staging.workloads = structuredClone(trace(row(PRODUCTION, "payments", "payments-api")).workloads); };

	test("one image name with another digest is not the same image", () => {
		expect(payments(undefined, sameImages).images.headline).toBe("mock-dev and admin@solid-k8s run the same images.");
		const rebuilt = payments(undefined, (staging) => {
			sameImages(staging);
			for (const pod of staging.workloads[0].pods) pod.containers[0].imageId = `example/payments-api@sha256:${"f".repeat(64)}`;
		}).images;
		expect(rebuilt.headline).toContain("same image names with different digests");
		expect(rebuilt.lines[0]).toEndWith("Digests: sha256:4e1f9ac24e1f and sha256:ffffffffffff.");
	});

	test("an unreported digest, or a bare image ID beside a registry digest, is not compared", () => {
		for (const imageId of [undefined, `sha256:${"f".repeat(64)}`]) {
			expect(payments(undefined, (staging) => {
				sameImages(staging);
				for (const pod of staging.workloads[0].pods) pod.containers[0].imageId = imageId;
			}).images.headline).toContain("Their digests could not be compared");
		}
	});

	test("one stored image is the same whatever the runtime calls it", () => {
		const hex = "4e1f9ac2".repeat(8);
		const withId = (id: string): Change => (trace) => { sameImages(trace); for (const pod of trace.workloads[0].pods) pod.containers[0].imageId = id; };
		const headline = (left: string, right: string) => payments(withId(left), withId(right)).images.headline;
		expect(headline(`sha256:${hex}`, `docker://sha256:${hex}`)).toEndWith("run the same images.");
		expect(headline(hex, `sha256:${hex}`)).toEndWith("run the same images.");
		expect(headline(`docker-pullable://a@sha256:${hex}`, `a@sha256:${hex}`)).toEndWith("run the same images.");
		expect(headline(`sha256:${hex}`, `docker://sha256:${"f".repeat(64)}`)).toContain("different digests");
		expect(headline("other://aa", "other://bb")).toContain("could not be compared");
	});

	test("an incomplete Pod list proves neither the same images nor a difference it may hide", () => {
		const truncated: Change = (trace) => { trace.workloads[0].podsTruncated = true; };
		expect(payments(truncated, sameImages).images.headline).toContain("It is not verified whether");
		expect(payments(truncated, truncated).images.headline).toContain("It is not verified whether");
		// The staging Pods were all read, so production's image does not run there.
		expect(payments(truncated).images.headline).toContain("run different images");
	});

	test("a container that is not ready does not run its image, and an old Pod's image is marked", () => {
		const { images } = compare("operations", "operations");
		expect(images.lines).toEqual(["app: mock-dev runs registry.example.test/operations:2.3.1, with registry.example.test/operations:2.3.0 not ready (ImagePullBackOff, old revision) and registry.example.test/operations:2.4.0 not ready (CrashLoopBackOff); admin@solid-k8s runs registry.example.test/operations:2.4.0."]);
		const nothingReady = compare("operations", "operations", ({ workloads: [workload] }) => { workload.pods = workload.pods.filter((pod) => !pod.ready); }).images;
		expect(nothingReady.lines[0]).toStartWith("app: mock-dev has registry.example.test/operations:2.3.0 not ready (ImagePullBackOff, old revision) and registry.example.test/operations:2.4.0 not ready (CrashLoopBackOff);");
	});

	test("two Pods of one Deployment are compared by their own containers", () => {
		const pods = ["payments-api-7d9c9b7f8d-k2r9p", "payments-api-7d9c9b7f8d-x4m8v"].map((name) => ({ ...row(PRODUCTION, "payments", name), kind: "Pod" }));
		const [left, right] = pods.map((pod) => {
			const read = trace(row(PRODUCTION, "payments", "payments-api"));
			read.target = { cluster: PRODUCTION, kind: "Pod", namespace: "payments", name: pod.name };
			// The mock's Pods share their container objects.
			const [, second] = read.workloads[0].pods;
			second.containers = second.containers.map((container) => ({ ...container, image: container.image.replace("4.2.0", "4.1.0") }));
			return { row: pod, read: { kind: "read", trace: read } satisfies DeliverySideRead };
		});
		expect(compareDelivery(left, right, "utc").images.lines[0]).toBe("app: mock-dev payments/payments-api-7d9c9b7f8d-k2r9p runs example/payments-api:4.2.0; mock-dev payments/payments-api-7d9c9b7f8d-x4m8v runs example/payments-api:4.1.0.");
	});
});

describe("which side is behind", () => {
	test("an available revision that only the other side applied proves the lag", () => {
		const { source } = payments();
		expect(source.headline).toBe("mock-dev is behind admin@solid-k8s.");
		expect(source.lines).toEqual([
			"admin@solid-k8s applied 9b7e4d2c. It is available to mock-dev but not applied there.",
			"Both follow https://git.example.test/shop/deploy.git at main.",
			"Their paths differ: overlays/production in mock-dev, overlays/staging in admin@solid-k8s.",
		]);
	});

	test("a side in sync with the revision that the other applied is not behind", () => {
		const { source } = payments((trace) => { trace.controllers[0].state = "delivered"; });
		expect(source.headline).toBe("Neither side can be called behind.");
		expect(source.lines[0]).toBe("admin@solid-k8s applied 9b7e4d2c. Argo CD found nothing to sync at it in mock-dev.");
	});

	test("when each side sees the other's applied revision, a no-op sync cannot order them", () => {
		const crossed = (applied: string, available: string, delivered: boolean): Change => (trace) => {
			setRevision("applied", applied)(trace);
			setRevision("available", available)(trace);
			trace.controllers[0].state = delivered ? "delivered" : "held";
		};
		for (const delivered of [true, false]) {
			const { source } = payments(crossed("aaa", "bbb", delivered), crossed("bbb", "aaa", !delivered));
			expect(source.headline).toBe("Neither side can be called behind.");
			expect(source.lines[0]).toContain("does not show which is newer");
		}
	});

	test("Argo CD and Flux revisions of one repository are compared by commit", () => {
		const { source, sides } = compare("operations", "operations");
		expect(source.headline).toBe("admin@solid-k8s is behind mock-dev.");
		expect(source.lines.join()).not.toContain("paths differ");
		expect(sides.map((side) => side.controllers[0].title)).toEqual(["Flux Kustomization flux-system/operations", "Argo CD Application argocd/operations"]);
	});

	test("different commits alone do not say which is newer", () => {
		const { source } = payments(setRevision("available", "c".repeat(40)));
		expect(source.headline).toBe("Neither side can be called behind.");
		expect(source.lines[0]).toContain("does not show which is newer");
	});

	test("another repository, target or an unread source is never ordered", () => {
		for (const [change, text] of [
			[setSource("https://git.example.test/shop/other.git"), "The sources differ."],
			[setRevision("configured", "release"), "follow different targets"],
			[setSource("ssh://git@git.example.test/shop/deploy"), "Neither side can be called behind."],
			[(trace) => { trace.controllers[0].sources = [{ label: "GitRepository flux-system/shop", object: { cluster: STAGING, kind: "GitRepository", namespace: "flux-system", name: "shop" } }]; }, "Neither side can be called behind."],
		] satisfies [Change, string][]) {
			const { headline } = payments(undefined, change).source;
			expect(headline).toContain(text);
			expect(headline).not.toContain("is behind");
		}
		expect(payments(undefined, setSource("ssh://git@git.example.test/shop/deploy")).source.lines[0]).toContain("overlap but are not identical");
	});

	test("a branch and a tag with one name are different targets", () => {
		const selects = (field: string): Change => (trace) => {
			trace.controllers[0].provider = "flux";
			for (const { role, evidence } of trace.controllers[0].revisions) if (role === "configured") evidence.field = field;
		};
		const { source } = payments(selects("spec.ref.branch"), selects("spec.ref.tag"));
		expect(source.headline).toContain("follow different targets");
		expect(source.lines[0]).toBe("The target is a branch in mock-dev and a tag in admin@solid-k8s.");
		// Without a ref, Flux follows its default branch.
		expect(payments(selects("spec.ref.branch"), selects("spec.ref")).source.headline).toBe("mock-dev is behind admin@solid-k8s.");
	});

	test("revisions that name no source of several are not ordered", () => {
		const several = (indexed: boolean): Change => (trace) => {
			const [controller] = trace.controllers;
			controller.sources = ["a", "b"].map((name) => ({ label: `https://git.example.test/${name}` }));
			controller.revisions = [0, 1].flatMap((sourceIndex) => controller.revisions.map((revision) => ({
				...revision, value: "1", sourceIndex: indexed || revision.role !== "applied" ? sourceIndex : undefined,
			})));
		};
		expect(payments(several(true), several(true)).source.headline).toStartWith("Both last applied");
		expect(payments(several(false), several(true)).source.lines[0]).toBe("The applied revision of mock-dev may be from an earlier source.");
	});

	test("a single source's revision from an earlier source is not compared", () => {
		const applied = setRevision("applied", "1.0.0");
		const switched: Change = (trace) => {
			applied(trace);
			for (const revision of trace.controllers[0].revisions) if (revision.role === "applied") delete revision.sourceIndex;
		};
		expect(payments(applied, applied).source.headline).toBe("Both last applied 1.0.0.");
		const missing: Change = (trace) => { trace.controllers[0].revisions = trace.controllers[0].revisions.filter(({ role }) => role !== "applied"); };
		expect(payments(switched, missing).source.lines.slice(0, 2)).toEqual([
			"No complete applied revision is reported for admin@solid-k8s.",
			"The applied revision of mock-dev may be from an earlier source.",
		]);
		const { source } = payments(switched, applied);
		expect(source.headline).toBe("Neither side can be called behind.");
		expect(source.lines[0]).toBe("The applied revision of mock-dev may be from an earlier source.");
	});

	test("Flux and Argo CD name one chart differently", () => {
		const chart = (provider: "argo" | "flux", name: string): Change => (trace) => {
			const [controller] = trace.controllers;
			const object = (kind: string) => ({ cluster: trace.cluster, kind, namespace: "flux-system", name: "x" });
			controller.provider = provider;
			controller.sources = provider === "argo"
				? [{ label: `https://charts.example.test (chart ${name})` }]
				: [{ label: name, object: object("HelmChart") }, { label: "https://charts.example.test", object: object("HelmRepository") }];
		};
		expect(payments(chart("flux", "redis"), chart("argo", "redis")).source.headline).toBe("mock-dev is behind admin@solid-k8s.");
		expect(payments(chart("flux", "redis"), chart("argo", "valkey")).source.headline).not.toContain("is behind");
	});

	test("a competing or unconfirmed claim cannot establish a lag", () => {
		for (const change of [
			(trace: DeliveryTrace) => { trace.claims[0].confirmation = "notReported"; },
			(trace: DeliveryTrace) => { trace.claims.push(trace.claims[0]); trace.claimsConflict = true; },
		]) {
			const { source } = payments(change);
			expect(source.headline).toBe("Neither side can be called behind.");
			expect(source.lines[0]).toContain("in mock-dev");
		}
	});
});

describe("each side", () => {
	test("keeps its own context, UID and blocker target", () => {
		const { sides } = compare("operations", "operations");
		expect(sides.map((side) => [side.title, side.identity])).toEqual([["This copy · mock-dev", "UID left"], [`Selected copy · ${STAGING}`, "UID right"]]);
		expect(sides[1].blockers[0].inspect).toMatchObject({ kind: "Application", name: "operations", cluster: STAGING });
	});

	test("a blocker on the selected copy itself can be opened, unlike one on the open copy", () => {
		const onSelf: Change = (trace) => { trace.controllers[0].blockers = [{ kind: "rollout", intentional: false, message: "late", evidence: [], inspect: trace.workloads[0].object }]; };
		const { sides } = payments(onSelf, onSelf);
		expect(sides[0].blockers[0].inspect).toBeNull();
		expect(sides[1].blockers[0].inspect).toMatchObject({ kind: "Deployment", cluster: STAGING });
	});

	test("a controller that finished is not the delivery, and its parents are not controllers", () => {
		const [catalog] = compare("tenant-catalog", "catalog").sides;
		expect(catalog.state).toBe("unverified");
		expect(catalog.controllers.map(({ title, badge }) => [title, badge?.label])).toEqual([["Argo CD Application argocd/tenant-catalog", "Reports delivered"]]);
	});

	test("a hold with no change waiting says so", () => {
		const [waiting] = payments().sides[0].blockers;
		expect(waiting.note).toBeUndefined();
		const [idle] = payments((production) => { production.controllers[0].state = "delivered"; }).sides[0].blockers;
		expect(idle.note).toBe("No change is known to wait for this.");
	});

	test("a denied or replaced side leaves the other side complete", () => {
		const left = row(PRODUCTION, "payments", "payments-api");
		const denied = compareDelivery({ row: left, read: { kind: "read", trace: trace(left) } }, { row: row(STAGING, "payments", "payments-api"), read: deliverySideFailure({ kind: "forbidden", message: "no" }) }, "utc");
		expect(denied.sides[1].failure).toStartWith("Access denied.");
		expect(denied.sides[0].state).toBe("held");
		expect(denied.images.lines[0]).toBe("app: mock-dev runs example/payments-api:4.2.0; admin@solid-k8s is unverified.");
		const replaced = compare("payments", "checkout-worker");
		expect(replaced.source.lines[0]).toContain("the copy in admin@solid-k8s was replaced");
		expect(replaced.sides[1].gaps[0].message).toContain("was replaced");
	});

	test("ready Pods without a delivery report are called out", () => {
		const { sides } = compare("todo", "todo-web");
		expect(sides[0].state).toBe("unverified");
		expect(sides[0].notes).toContain("Ready Pods do not prove that a revision was delivered.");
	});

	test("a reply about another object or UID is refused", () => {
		const asked = row(PRODUCTION, "payments", "payments-api", "opened");
		expect(deliverySideRead(asked, trace(asked)).kind).toBe("read");
		expect(deliverySideRead(asked, trace({ ...asked, cluster: STAGING })).kind).toBe("failed");
		expect(deliverySideRead(asked, trace({ ...asked, uid: "other" })).kind).toBe("failed");
	});
});
