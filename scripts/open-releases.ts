import { execFileSync } from "node:child_process";
import { type ReleasePull, type Replacement, retirementTargets } from "./release-versions";

export function openReleases(): ReleasePull[] {
	const output = execFileSync("gh", ["api", "--paginate", "repos/{owner}/{repo}/pulls?state=open&base=main",
		"--jq", '.[] | select(.head.repo.full_name == .base.repo.full_name and (.head.ref | startswith("release/app-v"))) | {number,state,draft,title,body,head,base,labels} | @json',
	], { encoding: "utf8" });
	return output.split("\n").filter(Boolean).map(line => JSON.parse(line));
}

export function retireNightlies(
	version: string,
	expected: string | undefined,
	replacement: Replacement | undefined,
	read: () => ReleasePull[],
	close: (number: number) => void,
) {
	let remaining = expected ?? "";
	for (;;) {
		const [number, ...others] = retirementTargets(read(), version, remaining, replacement);
		if (number === undefined) return;
		close(number);
		if (!others.length) return;
		// A maintainer can change another attempt while GitHub processes this close.
		remaining = remaining.split(",").filter(entry => !entry.startsWith(`${number}:`)).join(",");
	}
}

// Preflight has no side effects. Only retire old attempts once GitHub reports the replacement.
if (import.meta.main) {
	const { RETRY_SNAPSHOT, RELEASE_TAG, REPLACEMENT_PR, RELEASE_SHA, BRANCH_NAME } = process.env;
	if (!RELEASE_TAG || !RELEASE_SHA || !BRANCH_NAME) throw new Error("Missing release metadata.");
	const replacement = REPLACEMENT_PR
		? { number: Number(REPLACEMENT_PR), sha: RELEASE_SHA, branch: BRANCH_NAME }
		: undefined;
	const version = RELEASE_TAG.replace(/^app-v/, "");
	retireNightlies(version, RETRY_SNAPSHOT, replacement, openReleases, number => {
		execFileSync("gh", ["api", "--method", "PATCH", `repos/{owner}/{repo}/pulls/${number}`, "-f", "state=closed", "--silent"]);
	});
}
