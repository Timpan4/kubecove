import { expect, test } from "bun:test";
import type { PathFinding, PathObject, ServicePath } from "@/lib/types";
import { unexplainedFindings } from "./request-path-model";

const object = (kind: string, name: string): PathObject => ({ apiVersion: "v1", kind, namespace: "shop", name, uid: null, detail: null });
const denied: PathFinding = { code: "readIncomplete", severity: "unverified", message: "Pods could not be listed: permission denied.", next: null };
const missing: PathFinding = { code: "endpointsMissing", severity: "break", message: "No EndpointSlice exists for this Service.", next: null };
const service = (name: string, findings: PathFinding[]): ServicePath =>
	({ service: object("Service", name), serviceType: "ClusterIP", note: null, summary: "", findings, steps: [] });
const route = (name: string | null, finding: PathFinding) => ({ label: "/", backend: "", service: name, finding, clear: null });

test("a route hides only the findings of its own Service", () => {
	const routes = [route("a", denied), route("b", missing)];
	expect(unexplainedFindings({ routes }, service("a", [denied]))).toEqual([]);
	// The same words on the route to `a` say nothing about `b`.
	expect(unexplainedFindings({ routes }, service("b", [missing, denied]))).toEqual([denied]);
	expect(unexplainedFindings({ routes: [route(null, denied)] }, service("a", [denied]))).toEqual([denied]);
});
