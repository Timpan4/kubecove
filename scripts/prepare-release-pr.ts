import { appendFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import {
	RELEASE_TAG_PREFIX,
	type ReleaseBump,
	computeNextReleaseVersion,
	latestReleaseTagVersionFromRefs,
	updateWorkspaceReleaseVersions,
	shouldPrepareNightly,
	nightlyRetry,
	readWorkspaceReleaseVersions,
} from "./release-versions";
import { openReleases } from "./open-releases";
import { releaseSubject, updateChangelog } from "./release-notes";

// SAFETY: `validBumps` rejects any CLI value outside the release-bump union before it is used.
const bump = Bun.argv[2] as ReleaseBump | undefined;
const validBumps = new Set<ReleaseBump>(["patch", "minor", "major"]);

if (!bump || !validBumps.has(bump)) {
	fail("Usage: bun scripts/prepare-release-pr.ts <patch|minor|major>");
}

const latestTagVersion = readLatestRemoteReleaseTagVersion();
const currentVersion = latestTagVersion ?? "0.0.0";
const nextVersion = computeNextReleaseVersion(currentVersion, bump);
const latestTag = latestTagVersion ? `${RELEASE_TAG_PREFIX}${latestTagVersion}` : null;
if (latestTag) run("git", ["fetch", "--quiet", "--no-tags", "origin", `refs/tags/${latestTag}:refs/tags/${latestTag}`]);
const tagName = `${RELEASE_TAG_PREFIX}${nextVersion}`;
let branchName = `release/${tagName}`;
if (process.env.NIGHTLY_RELEASE === "true") {
	const published = run("gh", ["api", "repos/{owner}/{repo}/releases/latest", "--jq", ".tag_name"]).stdout.trim();
	const open = openReleases();
	const retry = nightlyRetry(open, nextVersion);
	const head = run("git", ["rev-parse", "HEAD"]).stdout.trim();
	const baseline = latestTag && run("git", ["rev-parse", latestTag + "^{commit}"]).stdout.trim();
	if (!shouldPrepareNightly(readWorkspaceReleaseVersions().packageVersion, latestTagVersion, published, head !== baseline, open.length > 0 && !retry)) {
		console.log(open.length ? "A release PR is already open." : "Main is already published.");
		process.exit(0);
	}
	if (!baseline || bump !== "patch") fail("Nightly releases require a previous release and a patch bump.");
	run("git", ["merge-base", "--is-ancestor", baseline, head]);
	const attempt = `${process.env.GITHUB_RUN_ID}-${process.env.GITHUB_RUN_ATTEMPT}`;
	if (!/^\d+-\d+$/.test(attempt)) fail("Scheduled preparation requires a GitHub run ID and attempt.");
	branchName += `-nightly-${attempt}`;
	if (retry) {
		writeOutput("retry", String(retry.number));
		writeOutput("retry_sha", retry.sha);
	}
	writeOutput("base", head);
}
const subjects = readReleaseSubjects(latestTag);
const today = new Date().toISOString().slice(0, 10);

updateWorkspaceReleaseVersions(nextVersion);
updateChangelog(nextVersion, today, subjects);

const title = `🔧 release KubeCove v${nextVersion}`;

writeOutput("version", nextVersion);
writeOutput("tag", tagName);
writeOutput("branch", branchName);
writeOutput("title", title);

console.error(`Prepared ${title} from ${latestTag ?? "no prior release tag"}.`);

function readLatestRemoteReleaseTagVersion(): string | null {
	const refs = run("git", [
		"ls-remote",
		"--tags",
		"origin",
		`refs/tags/${RELEASE_TAG_PREFIX}*`,
	]).stdout;
	return latestReleaseTagVersionFromRefs(refs);
}

function readReleaseSubjects(latestTag: string | null): string[] {
	const range = latestTag ? `${latestTag}..HEAD` : "HEAD";
	const result = run("git", ["log", "--no-merges", "-z", "--format=%s%x00%b", range]);
	const fields = result.stdout.split("\0");
	const subjects: string[] = [];
	for (let i = 0; i + 1 < fields.length; i += 2) {
		subjects.push(releaseSubject(fields[i] ?? "", fields[i + 1] ?? ""));
	}
	return subjects;
}

function writeOutput(key: string, value: string): void {
	const outputPath = process.env.GITHUB_OUTPUT;
	if (outputPath) appendFileSync(outputPath, `${key}=${value}\n`);
	console.log(`${key}=${value}`);
}

function run(command: string, args: string[]) {
	const result = spawnSync(command, args, { encoding: "utf8", stdio: "pipe" });
	if (result.status !== 0) {
		fail(`Command failed: ${[command, ...args].join(" ")}\n${result.stderr || result.stdout}`);
	}
	return { stdout: result.stdout ?? "", stderr: result.stderr ?? "" };
}

function fail(message: string): never {
	console.error(message);
	process.exit(1);
}
