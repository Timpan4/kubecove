/** What one listed object says about its delivery, worst first. */
export type DeliveryProblem = "failed" | "blocked" | "unverified" | "held" | "inProgress" | "noneReported";

export interface DeliveryListOwner {
	kind: string;
	namespace?: string | null;
	name: string;
}

/** Separate facts from one list row. `noneReported` never means delivered. */
export interface DeliveryListFacts {
	problem: DeliveryProblem;
	reason: string;
	/** Absent for an Application, whose row has it in `syncStatus`. */
	sync?: string;
	readiness: string;
	suspension: string;
	freshness: string;
	/** Absent for an Application, whose row has it in `healthStatus`. */
	workloadHealth?: string;
	reportedAt?: string;
	/** Absent for an Application, which belongs to the `project` in its row. */
	owner?: DeliveryListOwner;
}
