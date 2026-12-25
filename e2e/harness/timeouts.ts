// Matches the fast WDIO suite's Mocha budget.
export const readinessTimeoutMs = 30_000;
// How long a stop waits for a process to exit before it escalates or gives up. Tests that hold a
// process open on purpose shorten it, because they wait out the whole time at each stage.
export const stopTimeoutMs = Number(process.env.KUBECOVE_E2E_STOP_TIMEOUT_MS) || readinessTimeoutMs;
