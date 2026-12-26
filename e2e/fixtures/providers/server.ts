/**
 * Runs inside the lab's own cluster, mounted from a ConfigMap, so it imports nothing from the repository.
 *
 * - 9003 answers like OpenCost 1.122.0. Field names, rounding, `null` for a value OpenCost could not compute and
 *   the empty set of an interval without data follow core/pkg/opencost/allocation_json.go and
 *   pkg/costmodel/costmodel.go of that release.
 * - 9090 accepts every request and never answers, for the client's own time limit.
 * - 8080 is a chart repository. A spec publishes its files with PUT.
 */

type Recorded = {
	cluster: string;
	namespace?: string;
	controller?: string;
	controllerKind?: string;
	cpuCores: number;
	ramBytes: number;
	/** Per hour. `null` is what OpenCost sends for a price it could not compute. */
	hourlyCost: number | null;
	idle?: boolean;
};
/** Whole seconds since the Unix epoch. */
export type CostRecording = { gapStart: number; gapEnd: number; entries: Recorded[] };

const unallocated = "__unallocated__";
const round = (value: number) => Math.round(value * 1e6) / 1e6;
const iso = (seconds: number) => new Date(seconds * 1000).toISOString().replace(".000Z", "Z");
const units = new Map([["s", 1], ["m", 60], ["h", 3600], ["d", 86_400]]);

function seconds(text: string) {
	if (!/^(?:\d+[smhd])+$/.test(text)) return undefined;
	return [...text.matchAll(/(\d+)([smhd])/g)].reduce((total, [, amount, unit = ""]) => total + Number(amount) * (units.get(unit) ?? 0), 0);
}
function instant(text: string) {
	const value = /^\d+$/.test(text) ? Number(text) : Date.parse(text) / 1000;
	return Number.isFinite(value) ? value : undefined;
}
export function parseWindow(text: string, now = Math.floor(Date.now() / 1000)): [number, number] | undefined {
	const [from = "", to, ...rest] = text.split(",");
	if (rest.length) return undefined;
	if (to === undefined) {
		const length = seconds(from);
		return length ? [now - length, now] : undefined;
	}
	const start = instant(from);
	const end = instant(to);
	return start !== undefined && end !== undefined && end > start ? [start, end] : undefined;
}

const keyParts = new Map<string, (entry: Recorded) => string>([
	["cluster", (entry) => entry.cluster],
	["namespace", (entry) => entry.namespace ?? ""],
	["controllerKind", (entry) => entry.controllerKind ?? unallocated],
	["controller", (entry) => entry.controller ? `${entry.controllerKind ? `${entry.controllerKind}:` : ""}${entry.controller}` : unallocated],
]);

function allocation(name: string, entries: Recorded[], fields: string[], start: number, end: number, covered: number) {
	const hours = covered / 3600;
	const sum = (read: (entry: Recorded) => number) => entries.reduce((total, entry) => total + read(entry), 0);
	const cpu = sum((entry) => entry.cpuCores);
	const ram = sum((entry) => entry.ramBytes);
	// One value that is not a number makes the sum not a number, and OpenCost then sends null.
	const hourly = entries.some(({ hourlyCost }) => hourlyCost === null) ? null : sum((entry) => entry.hourlyCost ?? 0);
	const cost = (share: number) => hourly === null ? null : round(hourly * hours * share);
	const [first] = entries;
	const shown = (field: keyof Recorded) => fields.includes(field) ? { [field]: first?.[field] } : {};
	return {
		name,
		properties: first?.idle ? { cluster: first.cluster } : { cluster: first?.cluster, ...shown("namespace"), ...shown("controller"), ...shown("controllerKind") },
		window: { start: iso(start), end: iso(end) }, start: iso(start), end: iso(start + covered), minutes: round(covered / 60),
		cpuCores: round(cpu), cpuCoreRequestAverage: round(cpu), cpuCoreLimitAverage: 0, cpuCoreUsageAverage: round(cpu / 2), cpuCoreHours: round(cpu * hours),
		cpuCost: cost(0.5), cpuCostAdjustment: 0, cpuCostIdle: 0, cpuEfficiency: 0.5,
		gpuCount: 0, gpuHours: 0, gpuCost: 0, gpuCostAdjustment: 0, gpuCostIdle: 0, gpuEfficiency: 0,
		networkTransferBytes: 0, networkReceiveBytes: 0, networkCost: 0, networkCrossZoneCost: 0, networkCrossRegionCost: 0, networkInternetCost: 0,
		networkNatGatewayEgressCost: 0, networkNatGatewayIngressCost: 0, networkCostAdjustment: 0, loadBalancerCost: 0, loadBalancerCostAdjustment: 0,
		pvBytes: 0, pvByteHours: 0, pvCost: 0, pvs: null, pvCostAdjustment: 0,
		ramBytes: round(ram), ramByteRequestAverage: round(ram), ramByteLimitAverage: 0, ramByteUsageAverage: round(ram / 2), ramByteHours: round(ram * hours),
		ramCost: cost(0.5), ramCostAdjustment: 0, ramCostIdle: 0, ramEfficiency: 0.5,
		externalCost: 0, sharedCost: 0, totalCost: cost(1), totalEfficiency: hourly === null ? null : 0.5,
		lbAllocations: null, gpuAllocation: null,
	};
}

/** Filters are refused, so a client that needs one cannot pass by accident. */
export function allocations(recording: CostRecording, query: URLSearchParams, now?: number) {
	const refuse = (message: string) => ({ status: 400, body: { code: 400, message } });
	const window = parseWindow(query.get("window") ?? "", now);
	if (!window) return refuse("Invalid 'window' parameter");
	const [start, end] = window;
	const step = query.has("step") ? seconds(query.get("step") ?? "") : end - start;
	if (!step) return refuse("Invalid step parameter");
	const fields = (query.get("aggregate") ?? "").split(",").filter(Boolean);
	const unknown = fields.find((field) => !keyParts.has(field));
	if (unknown || !fields.length) return refuse(`the recording has no aggregate ${unknown ?? "default"}`);
	if (query.get("filter")) return refuse("the recording has no filters");
	const { gapStart, gapEnd, entries } = recording;
	const data = [];
	for (let from = start; from < end; from += step) {
		const to = from + step;
		const covered = step - Math.max(0, Math.min(to, gapEnd) - Math.max(from, gapStart));
		const groups = new Map<string, Recorded[]>();
		if (covered > 0) for (const entry of entries) {
			if (entry.idle && query.get("includeIdle") !== "true") continue;
			const name = entry.idle ? "__idle__" : fields.map((field) => keyParts.get(field)?.(entry)).join("/");
			groups.set(name, [...groups.get(name) ?? [], entry]);
		}
		data.push(Object.fromEntries([...groups].map(([name, group]) => [name, allocation(name, group, fields, from, to, covered)])));
	}
	return { status: 200, body: { code: 200, data } };
}

export function costServer(recording: CostRecording, port: number) {
	return Bun.serve({
		port,
		fetch(request) {
			const { pathname, searchParams } = new URL(request.url);
			if (pathname === "/healthz") return new Response(null, { status: 200 });
			if (request.method === "GET" && (pathname === "/allocation" || pathname === "/allocation/compute")) {
				const { status, body } = allocations(recording, searchParams);
				return Response.json(body, { status });
			}
			return new Response("404 page not found\n", { status: 404 });
		},
	});
}

export function silentServer(port: number) {
	return Bun.serve({ port, idleTimeout: 0, fetch: () => new Promise<Response>(() => {}) });
}

export function chartServer(port: number) {
	const files = new Map<string, Uint8Array<ArrayBuffer>>();
	return Bun.serve({
		port, maxRequestBodySize: 1_000_000,
		async fetch(request) {
			const { pathname } = new URL(request.url);
			if (pathname === "/healthz") return new Response("ok");
			if (!/^\/[a-z0-9-]+\/(?:index\.yaml|[a-z0-9-]+-\d+\.\d+\.\d+\.tgz)$/.test(pathname)) return new Response(null, { status: 404 });
			if (request.method === "PUT") {
				files.set(pathname, new Uint8Array(await request.arrayBuffer()));
				return new Response(null, { status: 201 });
			}
			const file = files.get(pathname);
			if (!file) return new Response(null, { status: 404 });
			return new Response(file, { headers: { "Content-Type": pathname.endsWith(".yaml") ? "text/yaml" : "application/gzip" } });
		},
	});
}

if (import.meta.main) {
	const [path] = Bun.argv.slice(2);
	if (!path) throw new Error("name the cost recording");
	costServer(await Bun.file(path).json(), 9003);
	silentServer(9090);
	chartServer(8080);
}
