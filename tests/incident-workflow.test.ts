import { describe, expect, test } from "bun:test";
import {
	buildIncidentSignals,
	type ConditionRow,
	type ContainerStatusRow,
} from "../src/features/resource-detail/helpers";
import { sortIncidentEvents } from "../src/features/resource-detail/incident-events";
import { buildIncidentTimeline } from "../src/features/resource-detail/incident-timeline";
import { incidentTimelineTitle } from "../src/features/resource-detail/incident-timeline-labels";
import { parseLogLine } from "../src/features/resource-detail/log-helpers";
import { buildResourceDetailReadSpec } from "../src/features/resource-detail/resourceDetailReadSpec";
import { filterResourcesByHealth } from "../src/features/resources/helpers";
import type { ResourceEventSummary, ResourceSummary } from "../src/lib/types";

function resource(overrides: Partial<ResourceSummary> = {}): ResourceSummary {
	const state = overrides.health === "degraded"
		? "degraded"
		: overrides.health === "attention"
			? "needsAttention"
			: "healthy";
	return {
		cluster: "kind-dev",
		kind: "Pod",
		name: "api-0",
		namespace: "default",
		age: "3m",
		status: "Running",
		ready: "true",
		health: "healthy",
		healthAssessment: {
			state,
			completeness: "complete",
			winningSources: ["kubernetes"],
			reasons: [`Test Kubernetes state is ${state}`],
			evidence: [{ source: "kubernetes", raw: state, state, current: true, reason: `Test Kubernetes state is ${state}` }],
		},
		...overrides,
	};
}

function event(overrides: Partial<ResourceEventSummary>): ResourceEventSummary {
	return {
		eventType: "Normal",
		reason: "Pulled",
		message: "Container image pulled",
		count: 1,
		lastSeen: "1m",
		lastSeenAt: "2026-05-19T10:00:00.000Z",
		source: "kubelet",
		namespace: "default",
		...overrides,
	};
}

describe("incident workflow helpers", () => {
	test("resource detail read spec keeps finite reads distinct and watch scope exact", () => {
		const spec = buildResourceDetailReadSpec(
			resource({
				dynamic: true,
				apiVersion: "apps.example.io/v1",
				group: "apps.example.io",
				version: "v1",
				plural: "widgets",
				namespaced: true,
			}),
			"KUBECONFIG",
			"applyClean",
			"kyaml",
		);

		expect(spec.identity.key).toBe("kind-dev:apps.example.io/v1:Pod:default:api-0");
		expect(spec.detailsEnabled).toBe(true);
		expect(spec.eventsEnabled).toBe(true);
		expect(spec.detailsQueryKey).not.toEqual(spec.eventsQueryKey);
		expect(spec.detailReadPermission).toEqual({
			kind: "resource",
			verb: "get",
			apiGroup: "apps.example.io",
			resource: "widgets",
			namespace: "default",
			name: "api-0",
		});
		expect(spec.resourceWatchKey).toEqual({
			resourceKind: {
				kind: "Pod",
				group: "apps.example.io",
				version: "v1",
				apiVersion: "apps.example.io/v1",
				plural: "widgets",
				namespaced: true,
			},
			namespace: "default",
		});
		expect(spec.eventWatch).toEqual({
			cluster: "kind-dev",
			kind: "Pod",
			name: "api-0",
			namespace: "default",
		});
	});

	test("canonical filters keep degraded and needs-attention separate", () => {
		const rows = [
			resource({ name: "healthy", status: "Running", ready: "true", health: "healthy" }),
			resource({ name: "pending", status: "Pending", health: "attention" }),
			resource({ name: "failed", status: "Failed", health: "degraded" }),
			resource({ name: "restarted", restarts: 2, health: "restarted" }),
		];

		expect(filterResourcesByHealth(rows, "attention").map((row) => row.name)).toEqual(["pending"]);
		expect(filterResourcesByHealth(rows, "healthy").map((row) => row.name)).toEqual([
			"healthy",
			"restarted",
		]);
		expect(filterResourcesByHealth(rows, "degraded").map((row) => row.name)).toEqual([
			"failed",
		]);
		expect(filterResourcesByHealth(rows, "restarted").map((row) => row.name)).toEqual([
			"restarted",
		]);
	});

	test("incident signals combine bad status, conditions, warning events, and actionable restarts", () => {
		const conditions: ConditionRow[] = [
			{
				type: "Ready",
				status: "False",
				reason: "ContainersNotReady",
				lastTransitionTime: "2026-05-19T09:55:00.000Z",
			},
		];
		const containers: ContainerStatusRow[] = [
			{
				name: "api",
				type: "container",
				ready: false,
				restartCount: 3,
				state: "waiting",
				reason: "CrashLoopBackOff",
				lastState: "terminated",
				lastReason: "Error",
				lastExitCode: 1,
				lastFinishedAt: "2026-05-19T09:59:00.000Z",
			},
		];
		const signals = buildIncidentSignals(
			resource({ status: "CrashLoopBackOff", ready: "false", restarts: 3 }),
			conditions,
			[event({ eventType: "Warning", reason: "BackOff", count: 4 })],
			containers,
			{ now: new Date("2026-05-19T10:00:00.000Z") },
		);

		expect(signals.map((signal) => signal.id)).toEqual([
			"container:api:waiting",
			"events:warnings",
			"restarts",
			"condition:Ready",
			"status",
			"ready",
		]);
		expect(signals[0]).toMatchObject({
			label: "api waiting",
			source: "container",
			tone: "error",
		});
		expect(signals.find((signal) => signal.id === "restarts")?.tone).toBe(
			"warning",
		);
	});

	test("incident signals prioritize failed containers before derived pod state", () => {
		const conditions: ConditionRow[] = [
			{
				type: "ContainersReady",
				status: "False",
				reason: "PodFailed",
				lastTransitionTime: "2026-06-12T18:01:00.000Z",
			},
			{
				type: "Ready",
				status: "False",
				reason: "PodFailed",
				lastTransitionTime: "2026-06-12T18:01:00.000Z",
			},
			{
				type: "PodReadyToStartContainers",
				status: "False",
				lastTransitionTime: "2026-06-12T18:01:00.000Z",
			},
		];
		const containers: ContainerStatusRow[] = [
			{
				name: "fail",
				type: "container",
				ready: false,
				restartCount: 0,
				state: "terminated",
				reason: "Error",
				exitCode: 42,
				finishedAt: "2026-06-12T18:01:00.000Z",
			},
		];
		const failedPod = resource({
			name: "issue-143-failure-control-99jns",
			status: "Failed",
			ready: "False",
			health: "degraded",
		});

		const signals = buildIncidentSignals(failedPod, conditions, [], containers);
		expect(signals.map((signal) => signal.id)).toEqual([
			"container:fail:terminated",
			"condition:ContainersReady",
			"condition:Ready",
			"condition:PodReadyToStartContainers",
			"status",
			"ready",
		]);
		expect(signals[0]).toMatchObject({
			label: "fail terminated",
			source: "container",
			tone: "error",
		});
		expect(signals[0].value).toContain("exit 42");

		const timeline = buildIncidentTimeline({
			resource: failedPod,
			conditions,
			events: [],
			containers,
		});
		const titles = timeline.map((item) => item.title);
		expect(titles).toContain("fail terminated");
		expect(titles).not.toContain("Status Failed");
		expect(titles).not.toContain("Ready False");
	});

	test("warning events sort ahead of normal events, then newest first", () => {
		const events = [
			event({
				eventType: "Normal",
				reason: "Started",
				lastSeenAt: "2026-05-19T10:05:00.000Z",
			}),
			event({
				eventType: "Warning",
				reason: "FailedMount",
				lastSeenAt: "2026-05-19T10:01:00.000Z",
			}),
			event({
				eventType: "Warning",
				reason: "BackOff",
				lastSeenAt: "2026-05-19T10:03:00.000Z",
			}),
		];

		expect(sortIncidentEvents(events).map((item) => item.reason)).toEqual([
			"BackOff",
			"FailedMount",
			"Started",
		]);
		expect(events.map((item) => item.reason)).toEqual([
			"Started",
			"FailedMount",
			"BackOff",
		]);
	});

	test("incident timeline orders events, conditions, restarts, and log metadata", () => {
		const timeline = buildIncidentTimeline({
			resource: resource({ status: "Pending", ready: "false" }),
			conditions: [
				{
					type: "Ready",
					status: "False",
					reason: "ContainersNotReady",
					lastTransitionTime: "2026-05-19T09:55:00.000Z",
				},
			],
			events: [
				event({
					eventType: "Warning",
					reason: "BackOff",
					message: "Back-off restarting failed container",
					count: 3,
					lastSeenAt: "2026-05-19T09:59:00.000Z",
				}),
				event({
					eventType: "Normal",
					reason: "Pulled",
					lastSeenAt: "2026-05-19T09:58:00.000Z",
				}),
			],
			containers: [
				{
					name: "api",
					type: "container",
					ready: false,
					restartCount: 2,
					state: "waiting",
					reason: "CrashLoopBackOff",
					lastReason: "Error",
					lastExitCode: 1,
					lastFinishedAt: "2026-05-19T09:57:00.000Z",
				},
			],
			logLines: [
				parseLogLine("2026-05-19T10:00:00Z request failed", 0),
				parseLogLine("untimestamped", 1),
			],
		});

		expect(timeline.map((item) => item.source)).toEqual([
			"condition",
			"restart",
			"event",
			"log",
			"container",
		]);
		expect(timeline.find((item) => item.source === "event")?.detail).toContain(
			"3 repeats",
		);
		expect(timeline.find((item) => item.source === "log")?.detail).toBe(
			"request failed",
		);
		expect(timeline.map((item) => item.title)).not.toContain("Status Pending");
		expect(timeline.map((item) => item.title)).not.toContain("Ready False");
	});

	test("incident timeline timestamps terminated containers at finish time", () => {
		const timeline = buildIncidentTimeline({
			resource: resource(),
			conditions: [],
			events: [],
			containers: [
				{
					name: "worker",
					ready: false,
					restartCount: 0,
					state: "terminated",
					exitCode: 1,
					startedAt: "2026-05-19T09:00:00.000Z",
					finishedAt: "2026-05-19T09:45:00.000Z",
				},
			],
		});

		expect(timeline).toHaveLength(1);
		expect(timeline[0]).toMatchObject({
			source: "container",
			timestamp: "2026-05-19T09:45:00.000Z",
		});
	});

	test("incident timeline titles name only a reported exit code, not one a message mentions", () => {
		const container = { type: "container", ready: false, restartCount: 0, message: "hook ended with exit 1" } as const;
		const timeline = buildIncidentTimeline({
			resource: resource(), conditions: [], events: [],
			containers: [{ ...container, name: "web", state: "waiting" }, { ...container, name: "job", state: "terminated", exitCode: 137 }],
		});
		expect(timeline.map((item) => incidentTimelineTitle(item, "Pod"))).toEqual(["job terminated with exit code 137", "web waiting"]);
	});

	test("incident timeline deduplicates repeated condition entries", () => {
		const timeline = buildIncidentTimeline({
			resource: resource(),
			conditions: [
				{ type: "Ready", status: "False", reason: "A" },
				{ type: "Ready", status: "False", reason: "A" },
			],
			events: [],
		});

		expect(timeline).toHaveLength(1);
		expect(timeline[0].id).toBe("condition:Ready:False");
	});

	test("incident timeline keeps same-time warning events with distinct messages", () => {
		const timeline = buildIncidentTimeline({
			resource: resource(),
			conditions: [],
			events: [
				event({
					eventType: "Warning",
					reason: "FailedMount",
					message: "secret missing",
					lastSeenAt: "2026-05-19T10:00:00.000Z",
				}),
				event({
					eventType: "Warning",
					reason: "FailedMount",
					message: "configmap missing",
					lastSeenAt: "2026-05-19T10:00:00.000Z",
				}),
			],
		});

		expect(timeline.map((item) => item.detail)).toEqual([
			"configmap missing",
			"secret missing",
		]);
	});

	test("incident timeline ignores malformed log timestamps for latest sample", () => {
		const timeline = buildIncidentTimeline({
			resource: resource(),
			conditions: [],
			events: [],
			logLines: [
				parseLogLine('time="not-a-time" malformed', 0),
				parseLogLine("2026-05-19T10:00:00Z valid", 1),
			],
		});

		expect(timeline).toHaveLength(1);
		expect(timeline[0]).toMatchObject({
			source: "log",
			detail: "valid",
			timestamp: "2026-05-19T10:00:00Z",
		});
	});

	test("incident timeline skips ready false for succeeded pods", () => {
		const timeline = buildIncidentTimeline({
			resource: resource({ status: "Succeeded", ready: "False" }),
			conditions: [],
			events: [],
		});

		expect(timeline).toEqual([]);
	});

	test("incident timeline skips completed readiness conditions for succeeded pods", () => {
		const timeline = buildIncidentTimeline({
			resource: resource({ status: "Succeeded", ready: "False" }),
			conditions: [
				{ type: "Ready", status: "False", reason: "PodCompleted" },
				{ type: "ContainersReady", status: "False", reason: "PodCompleted" },
				{ type: "PodReadyToStartContainers", status: "False" },
			],
			events: [],
		});

		expect(timeline).toEqual([]);
	});

	test("incident timeline keeps disruption target conditions", () => {
		const timeline = buildIncidentTimeline({
			resource: resource(),
			conditions: [
				{
					type: "DisruptionTarget",
					status: "True",
					reason: "EvictionByEvictionAPI",
					lastTransitionTime: "2026-05-19T09:50:00.000Z",
				},
			],
			events: [],
		});

		expect(timeline).toHaveLength(1);
		expect(timeline[0]).toMatchObject({
			source: "condition",
			tone: "info",
			timestamp: "2026-05-19T09:50:00.000Z",
		});
	});

	test("incident timeline stays empty for healthy resources", () => {
		expect(
			buildIncidentTimeline({
				resource: resource({ status: "Running", ready: "true", restarts: 0 }),
				conditions: [{ type: "Ready", status: "True" }],
				events: [],
				containers: [
					{
						name: "api",
						ready: true,
						restartCount: 0,
						state: "running",
					},
				],
			}),
		).toEqual([]);
	});
});
