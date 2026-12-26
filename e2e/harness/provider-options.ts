/** The optional parts of the lab, each with the specs that need it. Nothing is on by default. */
const fixtures = {
	metrics: { specs: ["metric-history"] },
	cost: { specs: ["workload-cost"] },
	/** A real OpenCost with its own Prometheus, beside the recorded one. */
	"cost-live": { specs: ["workload-cost"] },
} as const;
export type ProviderFixture = keyof typeof fixtures;

const isFixture = (name: string): name is ProviderFixture => Object.hasOwn(fixtures, name);

/** Reads `--fixtures metrics,cost`. */
export function parseFixtures(value: string | undefined): ProviderFixture[] {
	const names = [...new Set((value ?? "").split(",").filter(Boolean))];
	const unknown = names.find((name) => !isFixture(name));
	if (unknown) throw new Error(`--fixtures knows ${Object.keys(fixtures).join(", ")}, not ${unknown}`);
	return names.filter(isFixture);
}

/** The same for the runner's own option, which needs a value and the real suite. */
export function requestedFixtures(value: string | undefined, action: string) {
	if (action !== "run") throw new Error("--fixtures requires the real suite");
	const names = parseFixtures(value);
	if (!names.length) throw new Error("--fixtures requires a list");
	return names;
}

/** What a run without the matching option leaves out. */
export function excludedSpecs(enabled: readonly ProviderFixture[], recovery: boolean) {
	const included = new Set<string>(enabled.flatMap((name) => [...fixtures[name].specs]));
	const optional = new Set(Object.values(fixtures).flatMap(({ specs }) => [...specs]));
	return [...recovery ? [] : ["recovery-*"], ...[...optional].filter((spec) => !included.has(spec))].map((spec) => `./specs/real/${spec}.e2e.ts`);
}
