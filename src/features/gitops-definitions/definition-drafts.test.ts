import { expect, test } from "bun:test";
import { sessionEnded } from "@/lib/session-end";
import { type DefinitionDraft, definitionDrafts, draftsIn } from "./definition-drafts";

// Failure mode: the next person in this browser continues a draft of the previous one.
test("a draft ends with its session", () => {
	const scope = { context: "mock-dev" };
	const draft: DefinitionDraft = {
		id: "draft-1", scope, provider: "argo", target: null,
		original: [{ path: "app.yaml", content: "" }], files: [{ path: "app.yaml", content: "kind: Application" }],
	};
	let all: readonly DefinitionDraft[] = [];
	const stop = definitionDrafts.subscribe((next) => { all = next; });
	definitionDrafts.keep(draft);
	expect(draftsIn(all, scope)).toHaveLength(1);
	sessionEnded();
	expect(all).toHaveLength(0);
	expect(definitionDrafts.get("draft-1")).toBeUndefined();
	stop();
});
