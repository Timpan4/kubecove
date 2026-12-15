import { execFileSync } from "node:child_process";
import { nightlyRetry } from "./release-versions";

export function openReleases() {
	const output = execFileSync("gh", ["api", "--paginate", "repos/{owner}/{repo}/pulls?state=open&base=main",
		"--jq", '.[] | select(.head.repo.full_name == .base.repo.full_name and (.head.ref | startswith("release/app-v"))) | {number,state,draft,title,body,head,base,labels} | @json',
	], { encoding: "utf8" });
	return output.split("\n").filter(Boolean).map(line => JSON.parse(line));
}

// Re-read immediately before opening the replacement. Never push to an old branch.
if (import.meta.main) {
	const { RETRY_PR, RETRY_SHA, RELEASE_TAG } = process.env;
	const open = openReleases();
	if (open.length || RETRY_PR) {
		const retry = nightlyRetry(open, RELEASE_TAG?.replace(/^app-v/, "") ?? "");
		if (!retry || String(retry.number) !== RETRY_PR || retry.sha !== RETRY_SHA) {
			throw new Error("Open releases changed during preparation. Leaving them untouched.");
		}
		execFileSync("gh", ["api", "--method", "PATCH", `repos/{owner}/{repo}/pulls/${retry.number}`, "-f", "state=closed", "--silent"]);
	}
}
