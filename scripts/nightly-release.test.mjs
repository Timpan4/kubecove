import { test } from "node:test";
import assert from "node:assert/strict";
import { nightlyMergeDecision } from "./nightly-release.mjs";

const pull = {
  state: "open", head: { sha: "signed", ref: "release/app-v1.2.4", repo: { full_name: "a/b" } },
  base: { ref: "main", sha: "base" }, labels: [{ name: "release" }], title: "release KubeCove v1.2.4",
};
const expected = { sha: "signed", base: "base", repository: "a/b", branch: pull.head.ref, title: pull.title };
const runs = ["CI", "Parity", "CodSpeed", "Native tsrs checks"].map(name => ({ name, status: "completed", conclusion: "success" }));
const checks = [{ state: "pass", required: true }];
test("only merge the prepared patch after every workflow and check passes", () => {
  assert.equal(nightlyMergeDecision(pull, expected, checks, runs), "merge");
  const withoutNative = runs.slice(0, -1);
  assert.equal(nightlyMergeDecision(pull, expected, checks, withoutNative), "wait");
  assert.equal(nightlyMergeDecision(pull, expected, checks, [
    ...withoutNative, { name: "Native tsrs checks", status: "waiting" },
  ]), "wait");
  for (const change of [{ draft: true }, { state: "closed" }, { labels: [] }, { title: "other" },
    { head: { ...pull.head, sha: "edited" } }, { base: { ...pull.base, sha: "advanced" } }]) {
    assert.throws(() => nightlyMergeDecision({ ...pull, ...change }, expected, checks, runs));
  }
  assert.equal(nightlyMergeDecision(pull, expected, checks, runs.slice(1)), "wait");
  assert.equal(nightlyMergeDecision(pull, expected, [{ state: "pending", required: true }], runs), "wait");
  assert.throws(() => nightlyMergeDecision(pull, expected, [{ state: "fail" }], runs));
});
