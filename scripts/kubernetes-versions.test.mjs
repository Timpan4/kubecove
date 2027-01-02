import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { refreshVersions, supportText } from "./kubernetes-versions.mjs";
import { readyToMerge, refreshPullRequest } from "./kubernetes-pr.mjs";

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const manifest = "e2e/kubernetes-versions.json";
const docs = ["docs/decisions/0011-rolling-kubernetes-support.md", "docs/wiki/Install-and-Update.md"];
const versions = JSON.parse(read(manifest));
const hash = "a".repeat(64);

function release(version, digest = hash.repeat(2)) {
  const file = `envtest-v${version}-linux-amd64.tar.gz`;
  return [`v${version}`, { [file]: {
    hash: digest, selfLink: `https://github.com/kubernetes-sigs/controller-tools/releases/download/envtest-v${version}/${file}`,
  } }];
}
const image = version => `* v${version}: \`kindest/node:v${version}@sha256:${hash}\``;
const current = {
  envtest: { "1.36.2": hash.repeat(2), "1.37.0": hash.repeat(2) },
  matrix: ["1.36", "1.37"], images: { "1.36": `kindest/node:v1.36.4@sha256:${hash}`, "1.37": `kindest/node:v1.37.0@sha256:${hash}` },
  kind: { version: "v0.33.0" }, kubectl: { "v1.36.5": {} },
};
function sources() {
  return {
    latest: "1.38.0",
    releases: Object.fromEntries(["1.35.0", "1.36.10", "1.36.2", "1.37.0", "1.38.0", "1.38.1", "1.39.0-rc.1", "1.39.0"].map(v => release(v))),
    kind: {
      tag_name: "v0.34.0", body: image("1.37.0"),
      assets: Object.keys(versions.kind.checksums).map(key => ({ name: `kind-${key}`, digest: `sha256:${hash}` })),
    },
    kubectlHash: async () => hash,
  };
}

test("stable patches and API minors can land ahead of Kind without retiring older versions", async () => {
  const upstream = sources();
  const api = await refreshVersions(current, upstream);
  assert.deepEqual(Object.keys(api.envtest), ["1.36.10", "1.37.0", "1.38.0"]);
  assert.deepEqual(api.matrix, current.matrix);
  assert.match(supportText(api), /pending for 1.38/);
  upstream.kind.body = [image("1.38.0"), image("1.37.1"), image("1.36.0")].join("\n");
  const full = await refreshVersions(api, upstream);
  assert.deepEqual(full.matrix, ["1.36", "1.37", "1.38"]);
  assert.equal(full.images["1.36"], current.images["1.36"]);
  assert.ok(full.images["1.37"].includes("v1.37.1@"));
  assert.equal(full.kind.version, "v0.34.0");
  assert.deepEqual(full.kind.checksums, full.kubectl["v1.38.0"]);
  assert.equal(Object.keys(full.kind.checksums).length, 5);
  assert.doesNotMatch(supportText(full), /pending/);
  assert.deepEqual(await refreshVersions(full, upstream), full);
});

test("incomplete or changed checksums, prereleases and missing intermediate minors fail closed", async () => {
  for (const change of [
    feed => { delete feed.releases["v1.37.0"]; },
    feed => { feed.releases["v1.37.0"] = release("1.37.0", "b".repeat(128))[1]; },
    feed => { feed.latest = "1.39.0"; delete feed.releases["v1.38.0"]; delete feed.releases["v1.38.1"]; },
    feed => { feed.kind.prerelease = true; },
    feed => { feed.kind.body = image("1.37.0").replace(hash, "b".repeat(64)); },
    feed => { feed.kind.body = image("1.38.0"); feed.kind.assets.pop(); },
    feed => { feed.kind.body = image("1.38.0"); feed.kubectlHash = async () => "bad"; },
  ]) {
    const feed = sources();
    change(feed);
    await assert.rejects(refreshVersions(current, feed), String(change));
  }
});

test("version docs, PR trigger and the read-only compatibility job follow the same manifest", () => {
  for (const path of docs) assert.ok(read(path).includes(supportText(versions)));
  const workflow = Bun.YAML.parse(read(".github/workflows/kubernetes-versions.yml"));
  assert.deepEqual(workflow.on.pull_request.paths, [manifest]);
  const { compatibility, refresh } = workflow.jobs;
  assert.equal(compatibility.uses, "./.github/workflows/e2e.yml");
  assert.equal(compatibility.with["compatibility-only"], true);
  assert.equal(compatibility.secrets, undefined);
  assert.equal(refresh.if, "github.event_name != 'pull_request' && github.ref == 'refs/heads/main'");
  assert.equal(refresh.steps[0].with["persist-credentials"], false);
  assert.equal(refresh.steps.at(-1).if, "steps.versions.outputs.changed == 'true'");
});

const expected = { sha: "signed", base: "base", repository: "a/b", branch: "chore/kubernetes-versions-1-1", title: "update", matrix: versions.matrix };
const pull = {
  state: "open", title: expected.title, mergeable_state: "clean", base: { ref: "main", sha: "base" },
  head: { sha: "signed", ref: expected.branch, repo: { full_name: "a/b" } },
};
const checks = ["CI server", ...versions.matrix.map(key => `compatibility / Real Kubernetes ${key}`)].map(name => ({ name, state: "pass", conclusion: "SUCCESS" }));
const runs = ["CI", "Parity", "CodSpeed", "Kubernetes versions"].map(name => ({ name, status: "completed", conclusion: "success" }));

test("require every workflow, actual compatibility results and the unchanged signed PR", () => {
  const ready = (overrides, contexts = checks, workflows = runs) => readyToMerge({ ...pull, ...overrides }, expected, contexts, workflows);
  assert.ok(ready({}));
  for (const change of [{ draft: true }, { state: "closed" }, { title: "retitled" }, { head: { ...pull.head, sha: "edited" } },
    { head: { ...pull.head, repo: { full_name: "fork/b" } } }, { base: { ...pull.base, sha: "new" } }, { base: { ...pull.base, ref: "other" } }]) {
    assert.throws(() => ready(change));
  }
  assert.equal(ready({ mergeable_state: "blocked" }), false);
  for (const run of runs) assert.equal(ready({}, checks, runs.filter(item => item !== run)), false);
  assert.equal(ready({}, [...checks, { state: "pending", required: true }]), false);
  assert.throws(() => ready({}, [...checks, { state: "fail" }]));
  assert.throws(() => ready({}, checks.slice(1)));
  assert.throws(() => ready({}, [...checks.slice(0, -1), { ...checks.at(-1), conclusion: "SKIPPED" }]));
  assert.throws(() => ready({}, checks, [...runs, { status: "completed", conclusion: "cancelled" }]));
});

test("only the newly created PR can merge and both writes are pinned to their expected SHA", async () => {
  const writes = [];
  let existing = [pull];
  let signed = false;
  let created;
  let main = "base";
  let mergedParent = "base";
  let advanceAfterRead = false;
  const github = {
    rest: {
      git: {
        getRef: async () => ({ data: { object: { sha: main } } }),
        getCommit: async ({ commit_sha }) => {
          assert.equal(commit_sha, "merged");
          return { data: { parents: [{ sha: mergedParent }] } };
        },
      },
      actions: { listWorkflowRunsForRepo: "runs" },
      pulls: { list: "pulls", get: async () => {
        if (advanceAfterRead) main = "advanced";
        return { data: created };
      } },
    },
    paginate: async method => method === "pulls" ? existing : runs.map((run, id) => ({
      ...run, id, head_branch: created.head.ref, head_repository: pull.head.repo,
    })),
    graphql: async () => ({ repository: { pullRequest: { commits: { nodes: [{ commit: { oid: "signed", statusCheckRollup: { contexts: {
      nodes: checks.map(check => ({ ...check, status: "COMPLETED" })), pageInfo: { hasNextPage: false },
    } } } }] } } } }),
  };
  const writer = {
    rest: {
      git: { createRef: async ref => { assert.equal(ref.sha, "base"); writes.push("ref"); } },
      pulls: {
        create: async ({ head, title }) => {
          created = { ...pull, number: 7, head: { ...pull.head, ref: head }, title };
          writes.push("create");
          return { data: created };
        },
        merge: async input => { writes.push(input); return { data: { merged: true, sha: "merged" } }; },
      },
    },
    graphql: async (_, { input }) => {
      assert.equal(input.expectedHeadOid, "base");
      assert.deepEqual(input.fileChanges.additions.map(entry => entry.path), [manifest, ...docs]);
      return { createCommitOnBranch: { commit: { oid: "signed", signature: { isValid: signed } } } };
    },
  };
  const repo = { owner: "a", repo: "b" };
  const execute = () => refreshPullRequest({ github, writer, context: { repo, sha: "base", runId: 1 }, core: { warning() {}, notice() {} } });
  await execute();
  assert.deepEqual(writes, []);
  existing = [];
  await assert.rejects(execute(), /verified signature/);
  assert.deepEqual(writes, ["ref"]);
  signed = true;
  advanceAfterRead = true;
  await assert.rejects(execute(), /Main advanced/);
  assert.deepEqual(writes, ["ref", "ref", "create"]);
  advanceAfterRead = false;
  main = "base";
  mergedParent = "advanced";
  await assert.rejects(execute(), /already merged.*unexpected parent/);
  mergedParent = "base";
  await execute();
  assert.deepEqual(writes.at(-1), { ...repo, pull_number: 7, sha: "signed", merge_method: "squash", commit_title: created.title });
});
