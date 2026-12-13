import { setTimeout as delay } from "node:timers/promises";
import { followedWorkflows, mergeReadiness, readChecks, readRuns } from "./dependabot-automerge.mjs";

// Every patch changes package.json, so the path-filtered native workflow must report.
const releaseWorkflows = [...followedWorkflows, "Native tsrs checks"];

export function nightlyMergeDecision(pull, expected, checks, runs) {
  if (pull.state !== "open" || pull.draft || pull.title !== expected.title ||
      pull.head.repo?.full_name !== expected.repository || pull.head.ref !== expected.branch ||
      pull.head.sha !== expected.sha || pull.base.ref !== "main" || pull.base.sha !== expected.base ||
      !pull.labels.some(label => label.name === "release")) {
    throw new Error("Release PR changed during preparation. Review it manually.");
  }
  const { action, reason } = mergeReadiness(checks, runs, releaseWorkflows);
  if (action === "block") throw new Error(reason);
  return action === "arm" && checks.every(check => check.state === "pass") ? "merge" : "wait";
}

// Never leave auto-merge armed on a release branch someone can edit later.
export async function mergeNightly({ github, writer, context, core }) {
  const repo = context.repo;
  const expected = {
    repository: process.env.GITHUB_REPOSITORY, branch: process.env.BRANCH_NAME,
    sha: process.env.RELEASE_SHA, base: process.env.BASE_SHA, title: process.env.RELEASE_TITLE,
  };
  const number = Number(process.env.PR_NUMBER);
  for (;;) {
    const checks = await readChecks(github, repo, { number, sha: expected.sha });
    const runs = await readRuns(github, repo, expected.sha, expected.branch, releaseWorkflows);
    const { data: pull } = await github.rest.pulls.get({ ...repo, pull_number: number });
    if (nightlyMergeDecision(pull, expected, checks, runs) === "merge") break;
    core.info("Waiting for release checks on " + expected.sha);
    await delay(60000);
  }
  const { data } = await writer.rest.pulls.merge({
    ...repo, pull_number: number, sha: expected.sha, merge_method: "squash", commit_title: expected.title,
  });
  if (!data.merged) throw new Error(data.message);
  core.notice("Merged nightly patch at " + data.sha);
}
