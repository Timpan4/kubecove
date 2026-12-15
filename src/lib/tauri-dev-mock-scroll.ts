import type { ResourceEventSummary } from "./types";

// Match the benchmark's 500 warnings so the incident timeline also overflows.
export const OVERFLOW_EVENTS: ResourceEventSummary[] = Array.from(
    { length: 1_000 },
    (_, index) => ({
        eventType: index % 2 === 0 ? "Warning" : "Normal",
        reason: "Overflow",
        message: `Overflow event ${index}`,
        count: 1,
        lastSeen: "1m",
        lastSeenAt: "2026-06-29T10:02:00Z",
        source: "parity",
        namespace: "payments",
    }),
);
