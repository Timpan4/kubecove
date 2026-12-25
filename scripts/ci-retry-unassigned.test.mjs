import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { retryUnassignedJob } from "./ci-retry-unassigned.mjs";

// Failure modes: a real test failure is rerun until it passes, a cancelled run restarts,
// a push or release run is touched, and a long runner shortage loops forever.
const repo = { owner: "Timpan4", repo: "kubecove" };
// Shapes from run 51290408351, whose macOS job never got a runner.
const unassigned = { id: 7, name: "Desktop smoke (macos-15)", conclusion: "cancelled", runner_id: 0, runner_name: "", steps: [] };
const passed = { id: 8, name: "Desktop smoke (windows-latest)", conclusion: "success", runner_id: 41, steps: [{ name: "Checkout" }] };
const failed = { ...passed, id: 9, name: "Real Kubernetes 1.36", conclusion: "failure" };

async function exercise(jobs, extra = {}, siblings = []) {
  const reran = [];
  const warnings = [];
  const run = { id: 1, path: ".github/workflows/e2e.yml", event: "schedule", status: "completed", conclusion: "failure", run_attempt: 1, head_sha: "abc", ...extra };
  const github = {
    rest: { actions: {
      getWorkflowRun: async ({ run_id }) => { assert.equal(run_id, 1); return { data: run }; },
      listJobsForWorkflowRun: "jobs",
      listWorkflowRunsForRepo: "runs",
      reRunJobForWorkflowRun: async ({ job_id }) => { reran.push(job_id); },
    } },
    paginate: async (method, params) => {
      if (method === "runs") { assert.equal(params.head_sha, run.head_sha); return [run, ...siblings]; }
      assert.equal(method, "jobs"); assert.equal(params.filter, "latest");
      return jobs;
    },
  };
  await retryUnassignedJob({ github, context: { repo, payload: { workflow_run: { id: 1 } } }, core: { info() {}, warning: (message) => warnings.push(message) } });
  return { reran, warnings };
}

test("reruns only the job that no runner took", async () => {
  assert.deepEqual((await exercise([passed, unassigned])).reran, [7]);
  assert.deepEqual((await exercise([failed, unassigned])).reran, [7]);
  assert.deepEqual((await exercise([unassigned, { ...unassigned, id: 10 }])).reran, [7]);
});

test("leaves real failures and interrupted jobs alone", async () => {
  assert.deepEqual((await exercise([passed, failed])).reran, []);
  assert.deepEqual((await exercise([{ ...passed, conclusion: "cancelled" }])).reran, []);
  assert.deepEqual((await exercise([{ ...unassigned, runner_id: 41 }])).reran, []);
  assert.deepEqual((await exercise([{ ...unassigned, steps: [{ name: "Checkout" }] }])).reran, []);
});

test("ignores cancelled, active and unscheduled runs and other workflows", async () => {
  for (const extra of [{ conclusion: "cancelled" }, { status: "in_progress", conclusion: null }, { event: "push" }, { event: "workflow_dispatch" }, { path: ".github/workflows/release.yml" }]) {
    assert.deepEqual((await exercise([unassigned], extra)).reran, [], JSON.stringify(extra));
  }
});

test("does not cancel an active full run of the same commit", async () => {
  const other = { id: 2, path: ".github/workflows/e2e.yml", event: "workflow_dispatch", status: "in_progress" };
  assert.deepEqual((await exercise([unassigned], {}, [other])).reran, []);
  for (const extra of [{ status: "completed" }, { event: "push" }, { path: ".github/workflows/ci.yml" }]) {
    assert.deepEqual((await exercise([unassigned], {}, [{ ...other, ...extra }])).reran, [7], JSON.stringify(extra));
  }
});

test("stops after three attempts and says why", async () => {
  assert.deepEqual((await exercise([unassigned], { run_attempt: 2 })).reran, [7]);
  const last = await exercise([unassigned], { run_attempt: 3 });
  assert.deepEqual(last.reran, []);
  assert.match(last.warnings[0], /macos-15.* after 3 attempts/);
});

test("the workflow follows E2E and runs trusted code with only rerun access", () => {
  const workflow = readFileSync(new URL("../.github/workflows/ci-retry-unassigned.yml", import.meta.url), "utf8");
  assert.match(workflow, /workflow_run:\n {4}workflows: \[E2E\]\n {4}types: \[completed\]/);
  assert.match(workflow, /^permissions: \{\}$/m);
  assert.match(workflow, /ref: \$\{\{ github\.event\.repository\.default_branch \}\}/);
  assert.match(workflow, /permissions:\n {6}actions: write\n {6}contents: read\n {4}steps:/);
  assert.match(readFileSync(new URL("../.github/workflows/e2e.yml", import.meta.url), "utf8"), /^name: E2E$/m);
});
