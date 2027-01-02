import { readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { followedWorkflows, mergeReadiness, readChecks, readRuns } from "./dependabot-automerge.mjs";

const workflows = [...followedWorkflows, "Kubernetes versions"];
const prefix = "chore/kubernetes-versions-";
const paths = ["e2e/kubernetes-versions.json", "docs/decisions/0011-rolling-kubernetes-support.md", "docs/wiki/Install-and-Update.md"];

export function readyToMerge(pull, expected, checks, runs) {
  if (pull.state !== "open" || pull.draft || pull.title !== expected.title ||
      pull.head.repo?.full_name !== expected.repository || pull.head.ref !== expected.branch ||
      pull.head.sha !== expected.sha || pull.base.ref !== "main" || pull.base.sha !== expected.base) {
    throw new Error("The Kubernetes PR or its base changed. Review it manually.");
  }
  const { action, reason } = mergeReadiness(checks, runs, workflows);
  if (action === "block") throw new Error(reason);
  if (action !== "arm" || checks.some(check => check.state !== "pass")) return false;
  // A skipped job counts as passing in GitHub's rollup, but cannot qualify a minor.
  const successes = checks.filter(check => check.conclusion === "SUCCESS").map(check => check.name.split(" / ").at(-1));
  for (const name of ["CI server", ...expected.matrix.map(version => `Real Kubernetes ${version}`)]) {
    if (!successes.includes(name)) throw new Error(`Missing successful job: ${name}`);
  }
  return pull.mergeable_state === "clean";
}

export async function refreshPullRequest({ github, writer, context, core }) {
  const repo = context.repo;
  const repository = `${repo.owner}/${repo.repo}`;
  const base = context.sha;
  const branch = `${prefix}${context.runId}-${process.env.GITHUB_RUN_ATTEMPT}`;
  const title = "chore(ci): refresh Kubernetes compatibility versions";
  const open = await github.paginate(github.rest.pulls.list, { ...repo, state: "open", base: "main" });
  const existing = open.find(pr => pr.head.repo?.full_name === repository && pr.head.ref.startsWith(prefix));
  if (existing) {
    core.warning(`Review existing Kubernetes PR #${existing.number}. This run will not overwrite or merge it.`);
    return;
  }
  const checkBase = async () => {
    const { data: main } = await github.rest.git.getRef({ ...repo, ref: "heads/main" });
    if (main.object.sha !== base) throw new Error("Main advanced during the refresh. Review the update manually.");
  };
  await checkBase();

  const additions = paths.map(path => ({ path, contents: readFileSync(path).toString("base64") }));
  const { matrix, envtest } = JSON.parse(readFileSync(paths[0], "utf8"));
  await writer.rest.git.createRef({ ...repo, ref: `refs/heads/${branch}`, sha: base });
  const result = await writer.graphql(`mutation($input: CreateCommitOnBranchInput!) {
    createCommitOnBranch(input: $input) { commit { oid signature { isValid } } }
  }`, { input: {
    branch: { repositoryNameWithOwner: repository, branchName: branch },
    expectedHeadOid: base, message: { headline: title }, fileChanges: { additions },
  } });
  const commit = result.createCommitOnBranch.commit;
  if (!commit.signature?.isValid) throw new Error("The Kubernetes version commit lacks a verified signature.");
  const { data: pull } = await writer.rest.pulls.create({
    ...repo, base: "main", head: branch, title,
    body: `Tests API servers ${Object.keys(envtest).join(", ")} and Kind clusters ${matrix.join(", ")}. Only signed commit ${commit.oid} can merge automatically after all checks pass. Convert to draft to stop this run.`,
  });
  const expected = { number: pull.number, sha: commit.oid, base, branch, repository, title, matrix };
  const request = { ...repo, pull_number: pull.number };
  core.notice(`Opened ${pull.html_url} at ${commit.oid}`);
  // Like the scheduled patch release, never leave auto-merge armed on an editable branch.
  for (;;) {
    const checks = await readChecks(github, repo, expected);
    const runs = await readRuns(github, repo, commit.oid, branch, workflows);
    const { data: current } = await github.rest.pulls.get(request);
    if (readyToMerge(current, expected, checks, runs)) break;
    core.info(`Waiting for checks and branch rules on #${pull.number}`);
    await delay(60000);
  }
  // GitHub pins only the PR head during a merge. Check the live ref independently
  // of the PR snapshot, then report any concurrent merge during the API call.
  await checkBase();
  const { data } = await writer.rest.pulls.merge({ ...request, sha: commit.oid, merge_method: "squash", commit_title: title });
  if (!data.merged) throw new Error(data.message);
  const { data: merged } = await github.rest.git.getCommit({ ...repo, commit_sha: data.sha });
  if (merged.parents[0]?.sha !== base) {
    throw new Error(`PR #${pull.number} already merged at ${data.sha} with unexpected parent ${merged.parents[0]?.sha}. Check the main build.`);
  }
  core.notice(`Merged Kubernetes versions at ${data.sha}`);
}
