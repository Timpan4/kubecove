import { describe, expect, test } from "bun:test";
import { requiredPermissionForFriendlyError } from "../src/lib/friendly-errors";
import { requiredPermissionForResource, stepRbacHandoff } from "../src/features/rbac/handoff";
import { missingServiceAccountNamespace } from "../src/features/rbac/observedPermissions";

const target = {
	kind: "resource" as const,
	verb: "get",
	apiGroup: "",
	resource: "pods",
	namespace: "prod",
};

describe("RBAC verifier handoff steps", () => {
	const handoff = { target };

	test("applies a handoff once while it stays pending", () => {
		const first = stepRbacHandoff("", handoff);
		expect(first.apply).toBe(true);
		expect(stepRbacHandoff(first.key, handoff).apply).toBe(false);
	});

	test("applies the same action again after the pending handoff clears", () => {
		const first = stepRbacHandoff("", handoff);
		const cleared = stepRbacHandoff(first.key, undefined);
		expect(cleared).toEqual({ key: "", apply: false });
		expect(stepRbacHandoff(cleared.key, handoff).apply).toBe(true);
	});

	test("treats a different action as a new handoff", () => {
		const first = stepRbacHandoff("", handoff);
		const other = { target: { ...target, verb: "delete" } };
		expect(stepRbacHandoff(first.key, other).apply).toBe(true);
	});
});

describe("RBAC verifier ServiceAccount identity", () => {
	test("blocks ServiceAccount reviews without a nonblank namespace", () => {
		expect(missingServiceAccountNamespace({ kind: "serviceAccount", name: "api", namespace: "" })).toBe(true);
		expect(missingServiceAccountNamespace({ kind: "serviceAccount", name: "api", namespace: "   " })).toBe(true);
		expect(missingServiceAccountNamespace({ kind: "serviceAccount", name: "api" })).toBe(true);
	});

	test("allows named namespaces and identities that have no namespace", () => {
		expect(missingServiceAccountNamespace({ kind: "serviceAccount", name: "api", namespace: "team" })).toBe(false);
		expect(missingServiceAccountNamespace({ kind: "user", name: "ada" })).toBe(false);
		expect(missingServiceAccountNamespace({ kind: "group", name: "ops" })).toBe(false);
	});
});

describe("RBAC denied-action handoff", () => {
	test("uses only explicit attributes from a forbidden error", () => {
		expect(
			requiredPermissionForFriendlyError(
				{ kind: "forbidden", message: "pods is forbidden" },
				{ requiredPermission: target },
			),
		).toEqual(target);
	});

	test("never guesses attributes for generic or non-forbidden errors", () => {
		expect(
			requiredPermissionForFriendlyError(
				{ kind: "forbidden", message: "forbidden" },
				{},
			),
		).toBeNull();
		expect(
			requiredPermissionForFriendlyError(
				{ kind: "network", message: "timed out" },
				{ requiredPermission: target },
			),
		).toBeNull();
	});

	test("a supplied plural cannot turn a malformed Pod API version into a cluster-wide check", () => {
		const pod = { cluster: "dev", kind: "Pod", name: "api", namespace: null, age: "", health: "unknown", plural: "pods" } as const;
		for (const apiVersion of ["/v1", "apps/", "apps//v1", "v1/", " v1"]) {
			expect(requiredPermissionForResource({ ...pod, apiVersion }, "get")).toBeNull();
		}
		expect(requiredPermissionForResource({ ...pod, apiVersion: "v1", namespace: "payments" }, "get")?.kind).toBe("resource");
	});

	test("a padded built-in group still requires a namespace and resolves the canonical plural", () => {
		const row = {
			cluster: "dev", kind: "Deployment", apiVersion: "apps/v1", group: "apps ",
			name: "api", namespace: null, age: "", health: "unknown", plural: "deployments",
		} as const;
		expect(requiredPermissionForResource(row, "get")).toBeNull();
		expect(requiredPermissionForResource({ ...row, namespace: "payments", plural: undefined }, "get")).toEqual({
			kind: "resource", name: "api", namespace: "payments", resource: "deployments", apiGroup: "apps", verb: "get",
		});
		expect(requiredPermissionForResource({ ...row, group: "other ", namespace: "payments" }, "get")).toBeNull();
	});

	test("builds a target only from explicit resource API identity", () => {
		expect(
			requiredPermissionForResource(
				{
					cluster: "dev",
					kind: "Widget",
					name: "api",
					namespace: "prod",
					age: "",
					health: "unknown",
					group: "example.io",
					plural: "widgets",
					namespaced: true,
				},
				"get",
			),
		).toEqual({
			kind: "resource",
			verb: "get",
			apiGroup: "example.io",
			resource: "widgets",
			namespace: "prod",
			name: "api",
		});
		expect(
			requiredPermissionForResource(
				{ cluster: "dev", kind: "Pod", name: "api", namespace: "prod", age: "", health: "unknown" },
				"get",
			),
		).toBeNull();
	});
});
