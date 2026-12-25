import type { FleetApiReport, FleetContextReport } from "../../../src/lib/fleet-types";
import { isAppError } from "../../../src/lib/tauri";
import { configureFleet, FLEET_CONTEXTS, FLEET_STATES, fleetApiMock, fleetContextMock } from "../../../src/lib/tauri-dev-mock-fleet";
import type { AppError } from "../../../src/lib/types";

/** Reads as `Result` of serde. */
type Answer<T> = { Ok: T } | { Err: AppError };

interface FleetContextAnswers {
	context: string;
	report: Answer<FleetContextReport>;
	reportWithTls: Answer<FleetContextReport>;
	/** By the asked target version. The empty key asks for none. */
	apis: Record<string, Answer<FleetApiReport>>;
}

/** The target versions that scenarios ask for. */
const TARGETS = ["", "1.31", "1.35"];

function answer<T>(read: () => T): Answer<T> {
	try {
		return { Ok: read() };
	} catch (error) {
		if (!isAppError(error)) throw error;
		return { Err: error };
	}
}

/** Fixture for the GPUI driver: every answer of the mock, by state. */
export function exportFleet(_clusterContext: string) {
	const states = Object.fromEntries(FLEET_STATES.map((state) => {
		configureFleet(state);
		return [state, FLEET_CONTEXTS.map((context): FleetContextAnswers => ({
			context,
			report: answer(() => fleetContextMock(context, false)),
			reportWithTls: answer(() => fleetContextMock(context, true)),
			apis: Object.fromEntries(TARGETS.map((target) => [target, answer(() => fleetApiMock(context, target || undefined))])),
		}))];
	}));
	configureFleet("base");
	return { states };
}
