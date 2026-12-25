// GitHub gives up on a queued job when no hosted runner takes it, which happens to macOS jobs
// at busy hours. The job ends as cancelled without a runner or a step and fails the run.
// A cancelled run looks the same per job, but ends as cancelled instead of failure.
const e2ePath = ".github/workflows/e2e.yml";
const maxAttempts = 3;

export async function retryUnassignedJob({ github, context, core }) {
  const repo = context.repo;
  const { data: run } = await github.rest.actions.getWorkflowRun({ ...repo, run_id: context.payload.workflow_run.id });
  if (run.path !== e2ePath || run.event !== "schedule" || run.status !== "completed" || run.conclusion !== "failure") return;
  const jobs = await github.paginate(github.rest.actions.listJobsForWorkflowRun, { ...repo, run_id: run.id, filter: "latest" });
  const unassigned = jobs.filter((job) => job.conclusion === "cancelled" && !job.runner_id && !job.steps?.length);
  if (!unassigned.length) return;
  if (run.run_attempt >= maxAttempts) {
    core.warning(`No runner took ${unassigned.map((job) => job.name).join(", ")} after ${run.run_attempt} attempts.`);
    return;
  }
  // A scheduled and a dispatched run of one commit share a concurrency group, so a rerun would
  // cancel an active one. That run covers the same jobs.
  const siblings = await github.paginate(github.rest.actions.listWorkflowRunsForRepo, { ...repo, head_sha: run.head_sha });
  if (siblings.some((other) => other.id !== run.id && other.path === e2ePath && other.event !== "push" && other.status !== "completed")) return;
  // Rerunning one job keeps every other result, including real failures. The run is active
  // again after the first request, so any other unassigned job waits for the next completion.
  const [job] = unassigned;
  await github.rest.actions.reRunJobForWorkflowRun({ ...repo, job_id: job.id });
  core.info(`Reran ${job.name} of run ${run.id}: no runner had taken it.`);
}
