import { expect, test } from "bun:test";
import { ExecStart, reviewedExecIds } from "./execReview";

test("a pending terminal can register and close between review and the host recheck", () => {
	const startKey = new ExecStart();
	const reviewed = [{ startKey, id: null }];
	const host = new Set(["background"]);
	expect([...reviewedExecIds(host, reviewed)]).toEqual(["background"]);
	startKey.assign("initial");
	// No current tab remains to identify the host session while teardown runs.
	startKey.assign("unexpected");
	expect([...reviewedExecIds(host, reviewed)]).toEqual(["background", "initial"]);
	expect([...host]).toEqual(["background"]);
});
