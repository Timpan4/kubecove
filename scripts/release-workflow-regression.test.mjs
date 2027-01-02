import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, posix, win32 } from "node:path";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { parse } from "yaml";
import { buildGpuiManifest, gpuiUpdaterAssets, verifyUpdaterSignature } from "./gpui-release-manifest.mjs";

const workflow = parse(readFileSync(new URL("../.github/workflows/release.yml", import.meta.url), "utf8"));
const packaging = parse(readFileSync(new URL("../.github/workflows/server-packaging.yml", import.meta.url), "utf8"));
const gpuiRelease = parse(readFileSync(new URL("../.github/workflows/gpui-release.yml", import.meta.url), "utf8"));
const e2e = parse(readFileSync(new URL("../.github/workflows/e2e.yml", import.meta.url), "utf8"));
const targets = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"];

// The nested builders need an executable shim on PATH and unchanged artifact locations.
test("Cargo activation exports the platform shim only after successful setup", () => {
  const code = readFileSync(new URL("./ci-mbx-cargo.mjs", import.meta.url), "utf8").replace(/^import .*;\n/gm, "");
  for (const platform of ["linux", "darwin", "win32"]) {
    const paths = platform === "win32" ? win32 : posix;
    const home = platform === "win32" ? "C:\\Users\\runner" : "/home/runner";
    const env = { GITHUB_PATH: "path-file", GITHUB_ENV: "env-file", LOCALAPPDATA: paths.join(home, "AppData", "Local"), XDG_DATA_HOME: "/custom/data" };
    let data;
    if (platform === "win32") {
      data = env.LOCALAPPDATA;
    } else if (platform === "darwin") {
      data = paths.join(home, "Library", "Application Support");
    } else {
      data = env.XDG_DATA_HOME;
    }
    const shim = paths.join(data, "mbx", "bin");
    const writes = [];
    let installed = false;
    const context = {
      process: { platform, env }, join: paths.join, homedir: () => home, constants: { X_OK: 1 },
      execFileSync: (command, args) => {
        assert.equal(command, "mbx");
        assert.equal(JSON.stringify(args), JSON.stringify(["setup", "--yes"]));
        installed = true;
      },
      accessSync: (path) => { assert.ok(installed); assert.equal(path, paths.join(shim, platform === "win32" ? "cargo.exe" : "cargo")); },
      appendFileSync: (...args) => writes.push(args),
    };
    runInNewContext(code, context);
    assert.deepEqual(writes, [["path-file", `${shim}\n`], ["env-file", "MBX_TARGET_VIEWS=0\n"]]);
    writes.length = 0;
    assert.throws(() => runInNewContext(code, { ...context, execFileSync: () => { throw new Error("setup failed"); } }), /setup failed/);
    assert.deepEqual(writes, []);
    assert.throws(() => runInNewContext(code, { ...context, accessSync: () => { throw new Error("missing shim"); } }), /missing shim/);
    assert.deepEqual(writes, []);
  }
});

function job(name, source = workflow) {
  assert.ok(source.jobs[name], `Missing job: ${name}`);
  return source.jobs[name];
}

function step(job, name) {
  const found = job.steps.find((step) => step.name === name);
  assert.ok(found, `Missing step: ${name}`);
  return found;
}

test("release preparation commits frontend, backend, GPUI, server and Nix lock metadata", () => {
  const preparation = parse(readFileSync(new URL("../.github/workflows/prepare-release.yml", import.meta.url), "utf8"));
  const prepare = job("prepare", preparation);
  const commands = step(prepare, "Commit release branch").run;
  const staged = commands.match(/^\s*git add (.+)$/m)[1].split(/\s+/);
  for (const path of ["package.json", "bun.lock", "bun.nix", "rust/Cargo.toml",
    "rust/Cargo.lock", "rust/server/Cargo.toml", "rust/server/Cargo.lock",
    "rust/gpui/Cargo.toml", "rust/gpui/Cargo.lock", "CHANGELOG.md"]) {
    assert.ok(staged.includes(path), `Release commit omits ${path}`);
  }
  // A tag whose bun.nix disagrees with bun.lock fails every offline Nix build of it.
  const position = (name) => prepare.steps.indexOf(step(prepare, name));
  const regenerate = position("Regenerate bun.nix");
  assert.match(step(prepare, "Regenerate bun.nix").run, /^nix run --inputs-from \. bun2nix -- -o bun\.nix$/);
  assert.ok(position("Prepare release files") < regenerate, "bun.nix must be regenerated from the prepared bun.lock");
  assert.ok(regenerate < position("Commit release branch"), "bun.nix must be regenerated before the release commit");
});

test("release preparation does not use manual dispatch for required PR checks", () => {
  const preparation = parse(readFileSync(new URL("../.github/workflows/prepare-release.yml", import.meta.url), "utf8"));
  for (const { run = "" } of job("prepare", preparation).steps) {
    assert.doesNotMatch(run, /gh workflow run (ci|codspeed)\.yml/,
      "workflow_dispatch jobs cannot satisfy PR ruleset checks");
  }
  for (const name of ["ci", "codspeed", "parity"]) {
    const checks = parse(readFileSync(new URL(`../.github/workflows/${name}.yml`, import.meta.url), "utf8"));
    assert.deepEqual(checks.on.pull_request.types, ["opened", "synchronize", "reopened"]);
    assert.doesNotMatch(JSON.stringify(checks.jobs), /pull_request\.labels|RELEASE_PR|release\/app-v/);
  }
});

test("release creation and synchronization use the approved token with verified API commits", () => {
  const preparation = parse(readFileSync(new URL("../.github/workflows/prepare-release.yml", import.meta.url), "utf8"));
  const prepare = job("prepare", preparation);
  for (const name of ["Verify release automation token", "Commit release branch", "Open release PR"]) {
    assert.match(step(prepare, name).env.GH_TOKEN, /^\$\{\{ secrets\.NIX_LOCK_REFRESH_TOKEN \}\}$/);
  }
  assert.deepEqual(preparation.permissions, {
    contents: "read", actions: "read", checks: "read", "pull-requests": "read", statuses: "read",
  });
  assert.equal(step(prepare, "Merge the scheduled patch after CI").if,
    "github.event_name == 'schedule' && steps.open.outputs.number != ''");
  assert.match(step(prepare, "Commit release branch").run, /node scripts\/commit-release-pr\.mjs/);
});

test("release token preflight stops before writes when missing or rejected", () => {
  const preparation = parse(readFileSync(new URL("../.github/workflows/prepare-release.yml", import.meta.url), "utf8"));
  const prepare = job("prepare", preparation);
  const preflight = step(prepare, "Verify release automation token");
  assert.ok(prepare.steps.indexOf(preflight) < prepare.steps.indexOf(step(prepare, "Commit release branch")));
  for (const [token, rejected] of [["", false], ["fixture-auth", true], ["fixture-auth", false]]) {
    const result = spawnSync("bash", ["-c", `
      gh() {
        printf 'API probe %s\\n' "$*"
        if [ "$REJECTED" = true ]; then return 1; fi
      }
      ${preflight.run}
    `], { encoding: "utf8", env: { ...process.env, GH_TOKEN: token, GH_REPO: "owner/repo", REJECTED: String(rejected) } });
    assert.equal(result.status, token && !rejected ? 0 : 1, result.stderr);
    assert.equal(result.stdout.includes("API probe"), Boolean(token));
    assert.ok(!result.stdout.includes("fixture-auth"));
  }
});

test("release preparation creates verified commits without rewriting the branch", () => {
  const preparation = parse(readFileSync(new URL("../.github/workflows/prepare-release.yml", import.meta.url), "utf8"));
  const commands = step(job("prepare", preparation), "Commit release branch").run;
  assert.match(commands, /node scripts\/commit-release-pr\.mjs/);
  assert.doesNotMatch(commands, /git commit|git push|git checkout -B/);
  const script = readFileSync(new URL("./commit-release-pr.mjs", import.meta.url), "utf8")
    .replace(/^import .+;\r?\n/gm, "");
  const base = "a".repeat(40);
  const existing = "b".repeat(40);
  for (const parent of [null, existing]) {
    for (const valid of [true, false]) {
      const calls = [];
      let payload;
      const execute = () => runInNewContext(script, {
        Buffer,
        console: { log() {} },
        process: { env: { GH_REPO: "owner/repo", BRANCH_NAME: "release/app-v1.2.3", RELEASE_TITLE: "release: KubeCove v1.2.3" } },
        readFileSync: (path) => Buffer.from(`${path} contents`),
        spawnSync: (command, args, options) => {
          calls.push([command, ...args]);
          let stdout;
          if (command === "git") stdout = args[0] === "rev-parse" ? base : "package.json\0rust/server/Cargo.toml\0";
          else if (args[1] === "graphql") {
            payload = JSON.parse(options.input);
            stdout = JSON.stringify({ data: { createCommitOnBranch: { commit: { oid: "c".repeat(40), signature: { isValid: valid } } } } });
          } else if (args.includes("--paginate")) stdout = JSON.stringify([{ commits: [{ sha: existing, commit: { verification: { verified: true } } }] }]);
          else stdout = args[1].includes("matching-refs") ? JSON.stringify(parent ? [{ ref: "refs/heads/release/app-v1.2.3", object: { sha: parent } }] : []) : "{}";
          return { status: 0, stdout, stderr: "" };
        },
      });
      if (valid) assert.doesNotThrow(execute);
      else assert.throws(execute, /verified signature/);
      assert.equal(payload.variables.input.expectedHeadOid, parent ?? base);
      assert.deepEqual(payload.variables.input.branch, {
        repositoryNameWithOwner: "owner/repo",
        branchName: "release/app-v1.2.3",
      });
      assert.deepEqual(payload.variables.input.fileChanges.additions.map(({ path, contents }) => [path, Buffer.from(contents, "base64").toString()]),
        [["package.json", "package.json contents"], ["rust/server/Cargo.toml", "rust/server/Cargo.toml contents"]]);
      assert.equal(calls.filter((call) => call.includes("POST")).length, parent ? 0 : 1);
      assert.ok(calls.every((call) => !call.includes("push") && !call.includes("update-ref")));
    }
  }
});

test("release reruns reject unverified history before advancing an existing branch", () => {
  const script = readFileSync(new URL("./commit-release-pr.mjs", import.meta.url), "utf8")
    .replace(/^import .+;\r?\n/gm, "");
  const calls = [];
  assert.throws(() => runInNewContext(script, {
    Buffer,
    console: { log() {} },
    process: { env: { GH_REPO: "owner/repo", BRANCH_NAME: "release/app-v1.2.3", RELEASE_TITLE: "release: KubeCove v1.2.3" } },
    readFileSync: () => Buffer.from("contents"),
    spawnSync: (command, args) => {
      calls.push([command, ...args]);
      let stdout;
      if (command === "git") stdout = args[0] === "rev-parse" ? "a".repeat(40) : "package.json\0";
      else if (args.includes("--paginate")) stdout = JSON.stringify([
        { commits: [{ sha: "b".repeat(40), commit: { verification: { verified: true } } }] },
        { commits: [{ sha: "c".repeat(40), commit: { verification: { verified: false } } }] },
      ]);
      else if (args[1].includes("matching-refs")) stdout = JSON.stringify([{ ref: "refs/heads/release/app-v1.2.3", object: { sha: "b".repeat(40) } }]);
      else stdout = JSON.stringify({ data: { createCommitOnBranch: { commit: { oid: "d".repeat(40), signature: { isValid: true } } } } });
      return { status: 0, stdout, stderr: "" };
    },
  }), /unverified commit.*before rerunning/);
  assert.ok(calls.every((call) => !call.includes("graphql") && !call.includes("POST") && !call.includes("DELETE")));
});

test("release frontend checks finish before compilation-heavy tests", () => {
  const commands = [
    "bun run docs:check",
    "node --test scripts/desktop-release-channel.test.mjs scripts/release-workflow-regression.test.mjs",
    "bun run typecheck",
    "bun run lint",
  ];
  const frontend = job("frontend");
  const installed = frontend.steps.indexOf(step(frontend, "Install frontend dependencies"));
  const groups = frontend.steps.filter(({ parallel }) => parallel);
  assert.equal(groups.length, 1);
  const group = groups[0];
  const checked = frontend.steps.indexOf(group);
  assert.ok(checked > installed, "parallel checks need installed dependencies");
  assert.deepEqual(Object.keys(group), ["parallel"], "group failures must propagate");
  assert.deepEqual(group.parallel.map(({ run }) => run).sort(), commands.sort());
  for (const child of group.parallel) {
    assert.deepEqual(Object.keys(child).sort(), ["name", "run"], "each check must run and fail normally");
  }
  const tested = frontend.steps.indexOf(step(frontend, "Test frontend"));
  assert.ok(tested > checked, "Svelte compilation tests need the runner after parallel checks finish");
  assert.equal(frontend.steps[tested].run, "bun run test");
});

test("both container variants and architectures are verified before registry publication", () => {
  const build = job("container-build", packaging);
  assert.deepEqual(build.strategy.matrix.include.map(({ arch, variant }) => `${arch}/${variant}`).sort(),
    ["amd64/full", "amd64/slim", "arm64/full", "arm64/slim"]);
  const commands = step(build, "Build and verify container").run;
  assert.match(commands, /docker build[^\n]+--target "\$VARIANT"/);
  assert.match(commands, /scripts\/container-smoke\.sh/);
  assert.ok(commands.indexOf("scripts/container-smoke.sh") < commands.indexOf("docker save"));
  assert.doesNotMatch(commands, /docker push|docker login/);
  const shared = job("server-packaging");
  assert.equal(shared.uses, "./.github/workflows/server-packaging.yml");
  assert.equal(shared.with["release-tag"], "${{ github.ref_name }}");
  const verify = job("verify");
  assert.ok(verify.needs.includes("server-packaging"));
  assert.equal(step(verify, "Verify required jobs").env.SERVER_PACKAGING_RESULT, "${{ needs.server-packaging.result }}");
  assert.match(step(verify, "Verify required jobs").run, /test "\$\{SERVER_PACKAGING_RESULT\}" = "success"/);
  const publish = job("publish-containers");
  assert.equal(publish.permissions.packages, "write");
  assert.equal(publish.needs, "stage-release-assets");
  const publishCommands = step(publish, "Publish container images").run;
  assert.match(publishCommands, /docker load/);
  assert.match(publishCommands, /--password-stdin/);
  assert.match(publishCommands, /for variant in full slim/);
  assert.match(publishCommands, /for arch in amd64 arm64/);
  assert.match(publishCommands, /suffix="-slim"/);
  assert.match(publishCommands, /docker buildx imagetools create/);
  assert.doesNotMatch(publishCommands, /docker build --/);
});

test("native builds include Linux arm64 and both variants without a desktop runtime", () => {
  const build = job("server-build", packaging);
  assert.deepEqual(build.strategy.matrix.include.map(({ target }) => target).sort(), [...targets].sort());
  const web = step(build, "Build embedded web assets");
  assert.equal(web.env.KUBECOVE_PUBLIC_RUNTIME, "web");
  assert.equal(web.run, "bun --bun vite build");
  const native = step(build, "Build and package both native variants");
  assert.ok(build.steps.indexOf(web) < build.steps.indexOf(native));
  assert.match(native.run, /for variant in full slim/);
  assert.match(native.run, /cargo build --locked --release --manifest-path rust\/server\/Cargo\.toml --target/);
  assert.match(native.run, /--no-default-features/);
  assert.match(native.run, /scripts\/package-server\.sh/);
  assert.equal(step(build, "Upload server archive for release assembly").with.path, "kubecove-server_*");
  assert.doesNotMatch(JSON.stringify(build), /cache-apt-pkgs|apt-get install|webkit2gtk|appindicator|libsecret/);
});

test("native shell builds both variants with a nonempty command array", () => {
  const commands = step(job("server-build", packaging), "Build and package both native variants").run;
  // Replace external build/package tools with recordings; execute the real workflow loop.
  const result = spawnSync("bash", ["-euc", `
    cargo() { printf 'cargo %s\\n' "$*"; }
    bash() { printf 'package %s\\n' "$*"; }
    TARGET=aarch64-unknown-linux-gnu
    TAG_NAME=app-v1.2.3
    ${commands}
  `], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split("\n"), [
    "cargo build --locked --release --manifest-path rust/server/Cargo.toml --target aarch64-unknown-linux-gnu",
    "package scripts/package-server.sh aarch64-unknown-linux-gnu full 1.2.3",
    "cargo build --locked --release --manifest-path rust/server/Cargo.toml --target aarch64-unknown-linux-gnu --no-default-features",
    "package scripts/package-server.sh aarch64-unknown-linux-gnu slim 1.2.3",
  ]);
  // Bash 3.2 treats empty arrays as unset under nounset; the base command must never be empty.
  assert.match(commands, /build=\(cargo build/);
});

test("server build reuses pinned actions already used by release jobs", () => {
  const build = job("server-build", packaging);
  const existing = job("frontend");
  for (const action of ["actions/checkout", "oven-sh/setup-bun", "actions/cache"]) {
    const pinned = existing.steps.find(({ uses }) => uses?.startsWith(`${action}@`))?.uses;
    assert.match(pinned, /@[a-f0-9]{40}$/);
    assert.ok(build.steps.some(({ uses }) => uses === pinned), `${action} pin differs`);
  }
  for (const action of ["dtolnay/rust-toolchain", "jdx/mr-boxington-action"]) {
    assert.match(build.steps.find(({ uses }) => uses?.startsWith(`${action}@`))?.uses, /@[a-f0-9]{40}$/);
  }
});

// Release binaries must not inherit shared compiler outputs. E2E must wrap nested Cargo.
// Failure modes of the E2E cache: a job that differs from the saver in key, cache settings or
// compiler flags restores nothing it can use; a second cache setup in one job moves the
// builds into its own store, so the first restores for nothing; a second saver of the key
// fails its job; and Cargo started by Bun bypasses the cache unless the shim is on
// PATH before the suite runs.
test("release hosts train before building and use their native backend profile", () => {
  const server = job("server-build", packaging);
  const desktop = job("bundle", gpuiRelease);
  for (const [build, name, host] of [
    [server, "Build and package both native variants", "server"],
    [desktop, "Build GPUI client", "gpui"],
  ]) {
    const train = step(build, "Train backend release profile");
    const compile = step(build, name);
    assert.ok(build.steps.indexOf(train) < build.steps.indexOf(compile));
    assert.match(train.run, /rustup component add llvm-tools-preview/);
    assert.ok(train.run.includes("scripts/train-release-pgo.sh"));
    assert.ok(train.run.trim().endsWith(" " + host));
    for (const row of build.strategy.matrix.include) {
      const target = row["bundle-target"] ?? row.target;
      const key = "CARGO_TARGET_" + target.toUpperCase().replaceAll("-", "_") + "_RUSTFLAGS";
      const flags = compile.env[key] ?? compile.env.RUSTFLAGS;
      assert.match(flags, /-Cprofile-use=/);
      assert.ok(flags.endsWith("/" + host + "/backend.profdata"));
      assert.doesNotMatch(flags, /target-cpu=native/);
    }
  }
});

test("release artifacts use local mbx while Linux E2E jobs share one objects cache", () => {
  for (const build of [job("server-build", packaging), job("bundle", gpuiRelease)]) {
    const setup = build.steps.find(({ uses }) => uses?.startsWith("jdx/mr-boxington-action@"));
    assert.equal(setup?.with.backend, "local");
    assert.doesNotMatch(JSON.stringify(build), /swatinem\/rust-cache/);
    const activation = step(build, "Activate Cargo caching");
    assert.equal(activation.run, "node scripts/ci-mbx-cargo.mjs");
    const consumer = build.steps.find(({ run }) => run?.includes("for variant in full slim") || run?.includes("cargo build --locked"));
    assert.ok(build.steps.indexOf(activation) < build.steps.indexOf(consumer));
  }
  for (const check of [e2e.jobs["real-primary"], e2e.jobs["real-matrix"]]) {
    assert.match(step(check, "Run real suite").run, /^bun run e2e:real -- --kubernetes /);
    assert.doesNotMatch(JSON.stringify(check.steps), /webkit2gtk|gnome-keyring|xvfb-run/);
    const key = check.steps.find(({ id }) => id === "rust-cache");
    assert.equal(key?.run, "node scripts/ci-rust-cache-key.mjs e2e .github/workflows/e2e.yml e2e/lifecycle.ts rust ':!rust/gpui'");
    const setups = check.steps.filter(({ uses }) => uses?.startsWith("jdx/mr-boxington-action@"));
    assert.deepEqual(setups.map(({ with: inputs }) => inputs), [{
      version: "1.30.0",
      "working-directory": "rust",
      "cache-key": "${{ steps.rust-cache.outputs.key }}",
      "restore-keys": "${{ steps.rust-cache.outputs.prefix }}",
      "github-cache-mode": "objects",
      "isolate-objects-cache": true,
      "clean-target-before-export": true,
    }]);
    assert.equal(check.env?.CARGO_PROFILE_DEV_DEBUG, "line-tables-only");
    const activation = step(check, "Activate Cargo caching");
    assert.equal(activation.run, "node scripts/ci-mbx-cargo.mjs");
    const consumer = check.steps.find(({ run }) => run?.includes("bun run e2e:"));
    const order = [check.steps.find(({ uses }) => uses?.startsWith("dtolnay/rust-toolchain@")), key, setups[0], activation, consumer].map((entry) => check.steps.indexOf(entry));
    assert.deepEqual(order, order.toSorted((left, right) => left - right));
    assert.ok(!order.includes(-1));
    assert.doesNotMatch(JSON.stringify(check), /swatinem\/rust-cache/);
  }
  // The action saves on a push to the default branch only, and of these jobs one runs there.
  assert.equal(e2e.jobs["real-primary"].if, "${{ !inputs.compatibility-only && github.event_name == 'push' }}");
  assert.equal(e2e.jobs["real-primary"].strategy, undefined);
  assert.equal(e2e.jobs["real-matrix"].if, "${{ inputs.compatibility-only || github.event_name != 'push' }}");
  assert.deepEqual(Object.keys(e2e.on.push).sort(), ["branches", "paths-ignore"]);
  assert.deepEqual(e2e.on.push.branches, ["main"]);
  assert.deepEqual(Object.keys(workflow.on.push), ["tags"]);
  // Desktop smoke builds without a cache (e2e.yml has the reason), so it needs no shim.
  assert.doesNotMatch(JSON.stringify(e2e.jobs["desktop-smoke"]), /mr-boxington|ci-mbx-cargo|rust-cache/);
});

test("publishing can read build artifacts and waits for all release gates", () => {
  const publish = job("publish");
  assert.equal(publish.permissions.contents, "write");
  assert.deepEqual(publish.needs, ["prepare", "metadata", "publish-containers"]);
  assert.deepEqual(job("verify").needs, ["metadata", "frontend", "backend-rust", "kubernetes-compatibility", "server-packaging"]);
  assert.deepEqual(job("draft").needs, ["prepare", "metadata", "verify"]);
  const stage = job("stage-release-assets");
  assert.deepEqual(stage.needs, ["draft", "gpui", "metadata"]);
  assert.equal(stage.permissions.actions, "read");
  assert.equal(stage.permissions.contents, "write");
  assert.match(step(stage, "Download release build artifacts").run, /gh run download/);
  const serverUpload = step(stage, "Upload headless server release assets");
  assert.match(serverUpload.run, /gh release upload[^\n]+kubecove-server-\*\/kubecove-server_\*/);
  const gpuiUpload = step(stage, "Upload GPUI release assets");
  assert.match(gpuiUpload.run, /gh release upload "\$TAG_NAME" run-assets\/kubecove-gpui-release\/\* --clobber/);
  const verification = step(stage, "Verify final updater platform coverage");
  for (const upload of [serverUpload, gpuiUpload]) {
    assert.ok(stage.steps.indexOf(upload) < stage.steps.indexOf(verification));
  }

  // The reusable workflow signs and verifies before uploading the artifact used by the staging job.
  assert.equal(job("gpui").uses, "./.github/workflows/gpui-release.yml");
  const signed = job("sign", gpuiRelease);
  const artifact = step(signed, "Upload GPUI release assets");
  assert.equal(artifact.with.name, "kubecove-gpui-release");
  assert.ok(signed.steps.indexOf(step(signed, "Sign GPUI bundles")) < signed.steps.indexOf(artifact));
  assert.ok(signed.steps.indexOf(step(signed, "Verify signatures and write latest-desktop.json")) < signed.steps.indexOf(artifact));
});

function jobGuards(name) {
  const expression = job(name).if?.match(/^\$\{\{\s*([\s\S]+?)\s*\}\}$/);
  assert.ok(expression, `${name} must define a job-level condition`);
  return expression[1].split(/\s+&&\s+/).map((guard) => guard.trim()).toSorted();
}

const publishingJobs = ["stage-release-assets", "publish-containers", "publish"];

test("releases publish only after GPUI staging and container publication succeed", () => {
  assert.equal(job("publish-containers").needs, "stage-release-assets");
  for (const name of publishingJobs) {
    const dependencies = [job(name).needs].flat();
    assert.deepEqual(jobGuards(name), [
      "!cancelled()",
      "!inputs.gpui-dry-run",
      ...dependencies.map((dependency) => `needs.${dependency}.result == 'success'`),
    ].toSorted(), name);
  }
});

test("release drafts wait for backend checks and every Kubernetes compatibility leg", () => {
  const backend = job("backend-rust");
  const compatibility = job("kubernetes-compatibility");
  assert.equal(step(backend, "Setup Rust").with.components, "clippy");
  assert.match(step(backend, "Test shared backend").run, /cargo test --locked --workspace --manifest-path rust\/Cargo\.toml --features desktop-release/);
  assert.match(step(backend, "Lint shared backend").run, /cargo clippy --locked --workspace --manifest-path rust\/Cargo\.toml .* -D warnings/);
  assert.equal(compatibility.uses, "./.github/workflows/e2e.yml");
  assert.equal(compatibility.with["compatibility-only"], true);
  assert.ok(e2e.on.workflow_call.inputs["compatibility-only"].required);
  const matrix = job("real-matrix", e2e);
  assert.equal(matrix.needs, "versions");
  assert.equal(matrix.strategy.matrix.kubernetes, `\${{ fromJSON(needs.versions.outputs.minors) }}`);
  assert.match(job("versions", e2e).steps.at(-1).run, /jq -ce '\.matrix .*' e2e\/kubernetes-versions\.json/);
  const { matrix: minors, images } = JSON.parse(readFileSync(new URL("../e2e/kubernetes-versions.json", import.meta.url)));
  assert.deepEqual(minors.slice(0, 2), ["1.36", "1.37"]);
  assert.deepEqual(minors, Object.keys(images).filter(minor => Number(minor.split(".")[1]) >= 36));
  for (const minor of minors) assert.ok(images[minor].startsWith(`kindest/node:v${minor}.`));
  assert.equal(step(job("real-primary", e2e), "Run real suite").run, `bun run e2e:real -- --kubernetes ${minors[0]} --provider docker`);
  const verify = job("verify");
  const gate = step(verify, "Verify required jobs");
  const allSuccess = Object.fromEntries(Object.entries(gate.env).map(([key, expression]) => {
    const dependency = expression.match(/needs\.([\w-]+)\.result/)[1];
    assert.ok(verify.needs.includes(dependency));
    return [key, "success"];
  }));
  assert.equal(gate.env.BACKEND_RUST_RESULT, "${{ needs.backend-rust.result }}");
  assert.equal(gate.env.KUBERNETES_COMPATIBILITY_RESULT, "${{ needs.kubernetes-compatibility.result }}");
  const status = (env) => spawnSync("bash", ["-c", gate.run], { env: { ...process.env, ...env } }).status;
  assert.equal(status(allSuccess), 0);
  for (const key of Object.keys(allSuccess)) {
    assert.equal(status({ ...allSuccess, [key]: "failure" }), 1, key);
  }
});

// A dry run starts from a branch, so any job that reads `github.ref_name` as a release tag must not run.
test("a GPUI dry run starts only the GPUI job and can never write a release", () => {
  const input = workflow.on.workflow_dispatch.inputs["gpui-dry-run"];
  assert.deepEqual({ type: input.type, default: input.default }, { type: "boolean", default: false });
  const others = Object.keys(workflow.jobs).filter((name) => name !== "gpui" && !publishingJobs.includes(name));
  assert.ok(others.length > 0);
  for (const name of others) {
    const guards = name === "verify" ? ["!inputs.gpui-dry-run", "always()"] : ["!inputs.gpui-dry-run"];
    assert.deepEqual(jobGuards(name), guards, `${name} must skip a dry run`);
  }
  const gpui = job("gpui");
  assert.equal(gpui.uses, "./.github/workflows/gpui-release.yml");
  assert.deepEqual(gpui.permissions, { contents: "read" });
  assert.equal(gpui.if, "${{ !cancelled() && (inputs.gpui-dry-run || needs.metadata.result == 'success') }}");
  // `cond && '' || x` would fall through to x, so the tag expression must put the tag first.
  assert.equal(gpui.with["release-tag"], "${{ !inputs.gpui-dry-run && github.ref_name || '' }}");
  assert.deepEqual(gpuiRelease.permissions, { contents: "read" });
  for (const [name, gpuiJob] of Object.entries(gpuiRelease.jobs)) {
    assert.equal(gpuiJob.permissions, undefined, `${name} must keep read-only contents`);
    assert.doesNotMatch(JSON.stringify(gpuiJob), /gh release|GITHUB_TOKEN|GH_TOKEN/, `${name} must not reach releases`);
  }
});

test("GPUI bundles build on all three platforms and only the signing job holds the key", () => {
  const bundle = job("bundle", gpuiRelease);
  assert.deepEqual(bundle.strategy.matrix.include.map(({ platform, "bundle-target": target, format }) => `${platform}/${target}/${format}`), [
    "ubuntu-24.04/x86_64-unknown-linux-gnu/appimage",
    "macos-15/aarch64-apple-darwin/app,dmg",
    "windows-latest/x86_64-pc-windows-msvc/nsis",
  ]);
  const built = step(bundle, "Build GPUI client").run;
  assert.match(built, /cargo build --locked --release --manifest-path rust\/gpui\/Cargo\.toml --bin kubecove-gpui --target "\$BUNDLE_TARGET"/);
  assert.match(step(bundle, "Install cargo-packager").run, /^cargo install cargo-packager --version \d+\.\d+\.\d+ --locked$/);
  assert.match(step(bundle, "Bundle GPUI client").run, /cargo packager --manifest-path rust\/gpui\/Cargo\.toml --release --target "\$BUNDLE_TARGET"/);
  assert.equal(step(bundle, "Bundle GPUI client").env.APPIMAGE_EXTRACT_AND_RUN, undefined);
  assert.doesNotMatch(JSON.stringify(bundle), /secrets\./);
  const signing = step(job("sign", gpuiRelease), "Sign GPUI bundles");
  assert.equal(signing.env.TAURI_SIGNING_PRIVATE_KEY, "${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}");
  assert.match(signing.run, /bash scripts\/sign-gpui-release.sh gpui-release "\$version"/);
  assert.doesNotMatch(JSON.stringify(gpuiRelease), /tauri\.conf\.json|bun x tauri|bun install/);
  assert.match(step(bundle, "Bundle GPUI client").run, /cp "\$out\/\$\{product\}_\$\{version\}_aarch64\.dmg" "gpui-updater\/\$\{prefix\}_\$\{version\}_aarch64\.dmg"/);
  assert.match(step(job("sign", gpuiRelease), "Verify signatures and write latest-desktop.json").run, /node scripts\/gpui-release-manifest\.mjs/);
  for (const gpuiJob of Object.values(gpuiRelease.jobs)) {
    for (const { uses } of gpuiJob.steps.filter(({ uses }) => uses)) {
      assert.match(uses, /@[a-f0-9]{40}$/, `${uses} must be pinned`);
    }
  }
});

test("the ARM64 Nix runner adds swap before building the full release package", () => {
  const nix = job("nix");
  const swap = step(nix, "Add swap for ARM64 linking");
  const build = step(nix, "Build KubeCove");
  assert.equal(swap.if, "runner.arch == 'ARM64'");
  assert.ok(nix.steps.indexOf(swap) < nix.steps.indexOf(build));
  assert.match(swap.run, /sudo mkswap .*\n\s*sudo swapon /);
  assert.match(build.run, /nix build \.#kubecove /);
});

test("GPUI packages build and verify both sidecars for each installer target", () => {
  const manifest = readFileSync(new URL("../rust/gpui/Cargo.toml", import.meta.url), "utf8");
  assert.match(manifest, /\[package\.metadata\.packager\][^[]*externalBinaries = \["\.\.\/bin\/kubeconform", "\.\.\/bin\/helm-engine"\]/);
  const bundle = job("bundle", gpuiRelease);
  const sidecar = step(bundle, "Verify the target kubeconform sidecar");
  const packaging = step(bundle, "Bundle GPUI client");
  assert.ok(bundle.steps.indexOf(sidecar) < bundle.steps.indexOf(packaging));
  assert.equal(sidecar.env.BUNDLE_TARGET, packaging.env.BUNDLE_TARGET);
  assert.match(sidecar.run, /sidecar="rust\/bin\/kubeconform-\$BUNDLE_TARGET"/);
  assert.match(sidecar.run, /"\$sidecar" -v/);
  const engineDigests = readFileSync(new URL("../rust/bin/helm-engine.sha256", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  for (const { "bundle-target": target } of bundle.strategy.matrix.include) {
    const ending = target.includes("windows") ? ".exe" : "";
    const file = new URL(`../rust/bin/kubeconform-${target}${ending}`, import.meta.url);
    assert.ok(statSync(file).size > 0, target);
    assert.match(engineDigests, new RegExp(`^[a-f0-9]{64}  helm-engine-${target}${ending.replace(".", "\\.")}$`, "m"));
  }
  const engine = step(bundle, "Build the Helm engine sidecar");
  const go = step(bundle, "Setup Go");
  assert.match(go.uses, /^actions\/setup-go@[a-f0-9]{40}$/);
  assert.equal(go.if, undefined, "every desktop runner needs Go, including macOS");
  assert.equal(go.with["go-version-file"], "tools/helm-engine/go.mod");
  assert.ok(bundle.steps.indexOf(step(bundle, "Checkout")) < bundle.steps.indexOf(go));
  assert.ok(bundle.steps.indexOf(go) < bundle.steps.indexOf(engine));
  assert.equal(engine.run, 'node scripts/helm-engine.mjs "$BUNDLE_TARGET"');
  assert.ok(bundle.steps.indexOf(engine) < bundle.steps.indexOf(packaging));
  assert.match(packaging.run, /squashfs-root\/usr\/bin\/helm-engine version/);
  assert.match(packaging.run, /Contents\/MacOS\/helm-engine" version/);
  const build = step(bundle, "Build GPUI client");
  assert.match(build.env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS, /\+crt-static/);
  const windowsExe = step(bundle, "Check the Windows build needs no console or Visual C++ runtime");
  assert.match(windowsExe.run, /check-windows-exe\.mjs "rust\/gpui\/target\/\$BUNDLE_TARGET\/release\/kubecove-gpui\.exe"/);
  assert.ok(bundle.steps.indexOf(build) < bundle.steps.indexOf(windowsExe));
  assert.ok(bundle.steps.indexOf(windowsExe) < bundle.steps.indexOf(packaging));
  const glibc = step(bundle, "Check the AppImage starts on glibc 2.39");
  assert.match(glibc.run, /check-glibc-floor\.sh" 2\.39 /);
  assert.ok(bundle.steps.indexOf(packaging) < bundle.steps.indexOf(glibc));
  assert.ok(bundle.steps.indexOf(glibc) < bundle.steps.indexOf(step(bundle, "Upload unsigned GPUI bundle")));
  assert.match(packaging.run, /--appimage-extract usr\/bin\/kubeconform/);
  assert.match(packaging.run, /Contents\/MacOS\/kubeconform" -v/);
  const windowsInstall = step(bundle, "Verify the installed Windows kubeconform sidecar");
  assert.ok(bundle.steps.indexOf(packaging) < bundle.steps.indexOf(windowsInstall));
  assert.ok(bundle.steps.indexOf(windowsInstall) < bundle.steps.indexOf(step(bundle, "Upload unsigned GPUI bundle")));
  assert.equal(windowsInstall.if, "runner.os == 'Windows'");
  assert.equal(windowsInstall.shell, "pwsh");
  assert.match(windowsInstall.run, /Start-Process .* -ArgumentList "\/S \/D=\$installDir" -Wait -PassThru/);
  assert.match(windowsInstall.run, /desktop-release-channel\.mjs \$version prefix/);
  assert.match(windowsInstall.run, /gpui-updater\/\$\{prefix\}_\$\{version\}_x64-setup\.exe/);
  assert.match(windowsInstall.run, /Test-Path -LiteralPath \(Join-Path \$installDir "kubecove-gpui\.exe"\) -PathType Leaf/);
  assert.match(windowsInstall.run, /\$sidecar = Join-Path \$installDir "kubeconform\.exe"/);
  assert.match(windowsInstall.run, /& \$sidecar -v/);
});

// Disposable Ed25519 minisign key and prehashed signatures for 0.16.0 consolidated assets.
// The signer records the signed file's name, so each asset name has its own signature
// over a file of that name holding `fixtureData`.
const fixtureKey = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ1MUQxRDA5MTExQzA1Q0EKUldUVkhSMEpFUndGeXBlQ0MrdG15akZyVFQvYUxmQkJUT1ovU2V3NUhSSXNyZUg1eW5qc0M5bncK";
const fixtureSignatures = {
  "kubecove_0.16.0_x86_64.AppImage": "dW50cnVzdGVkIGNvbW1lbnQ6IGRpc3Bvc2FibGUgdGVzdCBzaWduYXR1cmUKUlVUVkhSMEpFUndGeXFEVzBTV05udEhKUkFyb2NwVjFBR0VhN05iY3RheUZHYUs1c2tOeXM0RDBmNis2K204bXNBdG1LTS9yUXZMeUxkUnIzZ3hvWUVXaEp2M3hSb1hmT2drPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1MjkwMTgyCWZpbGU6a3ViZWNvdmVfMC4xNi4wX3g4Nl82NC5BcHBJbWFnZQl2ZXJzaW9uOjAuMTYuMApyZENZUWdVenkxd3dPaXkxN2g0b1FOelcyWmhtTTBDWXBwR3hOZE8ya3BkVGFVTm11SUJxMDJEdFpuZFNiK0d4aytjbkhkNVdUTGo2OGptdW5VVVNDQT09Cg==",
  "kubecove_0.16.0_aarch64.app.tar.gz": "dW50cnVzdGVkIGNvbW1lbnQ6IGRpc3Bvc2FibGUgdGVzdCBzaWduYXR1cmUKUlVUVkhSMEpFUndGeXFEVzBTV05udEhKUkFyb2NwVjFBR0VhN05iY3RheUZHYUs1c2tOeXM0RDBmNis2K204bXNBdG1LTS9yUXZMeUxkUnIzZ3hvWUVXaEp2M3hSb1hmT2drPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1MjkwMTgyCWZpbGU6a3ViZWNvdmVfMC4xNi4wX2FhcmNoNjQuYXBwLnRhci5negl2ZXJzaW9uOjAuMTYuMApmTWI4dDgxRUFFTjdiRkZBUTVPQ2pVLzVBK29rZmo1NFNZZG5tUHNoRWVqcWFKM1FPeEtpVzkyN2RQS3A2ZElIR3BnUUU1THNla1BKeWRxc2RoSzJBZz09Cg==",
  "kubecove_0.16.0_x64-setup.exe": "dW50cnVzdGVkIGNvbW1lbnQ6IGRpc3Bvc2FibGUgdGVzdCBzaWduYXR1cmUKUlVUVkhSMEpFUndGeXFEVzBTV05udEhKUkFyb2NwVjFBR0VhN05iY3RheUZHYUs1c2tOeXM0RDBmNis2K204bXNBdG1LTS9yUXZMeUxkUnIzZ3hvWUVXaEp2M3hSb1hmT2drPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1MjkwMTgyCWZpbGU6a3ViZWNvdmVfMC4xNi4wX3g2NC1zZXR1cC5leGUJdmVyc2lvbjowLjE2LjAKZ1F5eEtoVStCbjFxdWRTOXhhQkxqMzZoenl5YWxjZTRUZFJTeVBFTnpuQ2lvK09QcVV1dFp4cVpwb3pBWGpCYjBmbFRGK0o3Z1o5OUVsdTdld2tQRFE9PQo=",
};
const fixtureName = "kubecove_0.16.0_x86_64.AppImage";
const fixtureSignature = fixtureSignatures[fixtureName];
const fixtureData = Buffer.from("kubecove fixture\n");

test("GPUI signature verification accepts only the updater key, the exact bytes, the signed version and the signed file name", () => {
  const signature = { publicKey: fixtureKey, signature: fixtureSignature, data: fixtureData, version: "0.16.0", name: fixtureName };
  assert.doesNotThrow(() => verifyUpdaterSignature(signature));
  // A signature made for another asset is refused, as the client refuses legacy builds.
  assert.throws(() => verifyUpdaterSignature({ ...signature, name: "kubecove_0.16.0_x64-setup.exe" }), /file:kubecove_0\.16\.0_x64-setup\.exe/);
  const productionKey = JSON.parse(readFileSync(new URL("../rust/gpui/updater.json", import.meta.url), "utf8")).public_key;
  assert.throws(() => verifyUpdaterSignature({ ...signature, publicKey: productionKey }), /different key/);
  assert.throws(() => verifyUpdaterSignature({ ...signature, data: Buffer.from("kubecove fixture!\n") }), /does not match the file/);
  assert.throws(() => verifyUpdaterSignature({ ...signature, version: "1.2.4" }), /version:1\.2\.4/);
  // Rewriting the version inside the trusted comment breaks the global signature.
  const forged = Buffer.from(Buffer.from(fixtureSignature, "base64").toString("utf8").replace("version:0.16.0", "version:1.2.4")).toString("base64");
  assert.throws(() => verifyUpdaterSignature({ ...signature, signature: forged, version: "1.2.4" }), /trusted comment signature/);
  assert.throws(() => verifyUpdaterSignature({ ...signature, signature: Buffer.from("not a signature").toString("base64") }), /not a minisign signature/);
});

test("latest-desktop.json lists every platform with its release URL and signature, or fails", () => {
  const version = "0.16.0";
  const files = Object.fromEntries([...new Set(Object.values(gpuiUpdaterAssets(version)))]
    .flatMap((name) => [[name, fixtureData], [`${name}.sig`, Buffer.from(fixtureSignatures[name])]]));
  const build = (names, overrides = {}) => buildGpuiManifest({
    version, tag: `app-v${version}`, repository: "owner/repo", notes: "Notes", publicKey: fixtureKey,
    pubDate: "2026-11-09T00:00:00Z", names, read: (name) => files[name], ...overrides,
  });
  const manifest = build(Object.keys(files));
  assert.deepEqual(Object.keys(manifest), ["version", "notes", "pub_date", "platforms"]);
  assert.deepEqual(Object.keys(manifest.platforms).sort(), ["darwin-aarch64", "linux-x86_64", "windows-x86_64"]);
  assert.equal(manifest.platforms["linux-x86_64"].url, "https://github.com/owner/repo/releases/download/app-v0.16.0/kubecove_0.16.0_x86_64.AppImage");
  assert.equal(manifest.platforms["darwin-aarch64"].url, "https://github.com/owner/repo/releases/download/app-v0.16.0/kubecove_0.16.0_aarch64.app.tar.gz");
  assert.equal(manifest.platforms["windows-x86_64"].signature, fixtureSignatures["kubecove_0.16.0_x64-setup.exe"]);
  for (const missing of Object.keys(files)) {
    assert.throws(() => build(Object.keys(files).filter((name) => name !== missing)), new RegExp(`Missing ${missing.replaceAll(".", "\\.")}\\.`));
  }
  assert.throws(() => build(Object.keys(files), { tag: "feat/branch" }), /does not match app version/);
});

test("only the consolidated product gets new manifests after 0.15.1", async () => {
  const { desktopReleaseChannel } = await import("./desktop-release-channel.mjs");
  for (const frozen of ["0.15.1", "0.15.2"]) {
    assert.throws(() => desktopReleaseChannel(frozen), /pitstop/);
  }
  assert.equal(desktopReleaseChannel("0.15.1", { dryRun: true }).manifest, "latest-desktop.json");
  for (const version of ["0.16.0", "1.0.0"]) {
    assert.equal(desktopReleaseChannel(version).manifest, "latest-desktop.json");
    assert.equal(gpuiUpdaterAssets(version)["linux-x86_64"], `kubecove_${version}_x86_64.AppImage`);
  }
});

test("final verification rejects every missing archive, checksum, installer or updater platform", () => {
  const verification = step(job("stage-release-assets"), "Verify final updater platform coverage");
  const code = verification.run.match(/node <<'EOF'\n([\s\S]+)\nEOF/)[1];
  const version = "0.16.0";
  const assets = [
    ...targets.flatMap((target) => ["", "-slim"].flatMap((suffix) => {
      const archive = `kubecove-server_${version}_${target}${suffix}.tar.gz`;
      return [archive, `${archive}.sha256`];
    })),
    ...[...new Set(Object.values(gpuiUpdaterAssets(version)))].flatMap((bundle) => [bundle, `${bundle}.sig`]),
    `kubecove_${version}_aarch64.dmg`,
    "latest-desktop.json",
  ];
  const gpuiPlatforms = Object.fromEntries(Object.entries(gpuiUpdaterAssets(version)).map(([key, name]) =>
    [key, { signature: "sig", url: `https://github.com/owner/repo/releases/download/app-v${version}/${name}` }]));
  const validate = (names, gpui = { version, platforms: gpuiPlatforms }) => runInNewContext(code, {
    process: { env: { UPDATER_CHECK_DIR: "/check", RELEASE_VERSION: version, MANIFEST: "latest-desktop.json", PREFIX: "kubecove" } },
    require: (name) => {
      assert.equal(name, "node:fs");
      return { readFileSync: (path) => {
        if (path === "/check/assets.txt") return names.join("\n");
        assert.equal(path, "/check/latest-desktop.json");
        return JSON.stringify(gpui);
      } };
    },
  });
  assert.doesNotThrow(() => validate(assets));
  for (const missing of assets) {
    assert.throws(() => validate(assets.filter((asset) => asset !== missing)), /missing assets/);
  }
  for (const missing of Object.keys(gpuiPlatforms)) {
    const coverage = Object.fromEntries(Object.entries(gpuiPlatforms).filter(([key]) => key !== missing));
    assert.throws(() => validate(assets, { version, platforms: coverage }), /missing GPUI platforms/);
  }
  assert.throws(() => validate(assets, { version: "1.2.2", platforms: gpuiPlatforms }), /missing GPUI platforms/);
  const elsewhere = { ...gpuiPlatforms, "linux-x86_64": { signature: "sig", url: "https://example.com/other.AppImage" } };
  assert.throws(() => validate(assets, { version, platforms: elsewhere }), /missing GPUI platforms: linux-x86_64/);
  const final = step(job("publish"), "Publish completed release");
  assert.equal(final.if, "needs.prepare.outputs.release-draft == 'true'");
});

test("prepare and stage-release-assets reject an already-published release", () => {
  const detect = step(job("prepare"), "Detect existing release state");
  const stageCheck = step(job("stage-release-assets"), "Verify release is still a draft");
  const stageSteps = job("stage-release-assets").steps.map((entry) => entry.name);
  assert.ok(stageSteps.indexOf("Verify release is still a draft") < stageSteps.indexOf("Upload headless server release assets"));

  const runGuard = (script, mode) => {
    const dir = mkdtempSync(join(tmpdir(), "kubecove-release-guard-"));
    try {
      const ghPath = join(dir, "gh");
      const outputPath = join(dir, "github-output.txt");
      writeFileSync(outputPath, "");
      writeFileSync(
        ghPath,
        mode === "404"
          ? "#!/usr/bin/env bash\necho 'release not found' >&2\nexit 1\n"
          : `#!/usr/bin/env bash\necho '${mode}'\n`,
      );
      chmodSync(ghPath, 0o755);
      const result = spawnSync("bash", ["--noprofile", "--norc", "-c", script], {
        cwd: dir,
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${dir}:${process.env.PATH ?? ""}`,
          GITHUB_OUTPUT: outputPath,
          TAG_NAME: "app-v1.2.3",
        },
      });
      return { status: result.status, stderr: result.stderr, output: readFileSync(outputPath, "utf8") };
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };

  const published = runGuard(detect.run, "false");
  assert.notEqual(published.status, 0);
  assert.match(published.stderr, /already published; refusing to overwrite live release assets/);
  assert.equal(published.output, "");

  const draft = runGuard(detect.run, "true");
  assert.equal(draft.status, 0);
  assert.equal(draft.output, "release-draft=true\nrelease-exists=true\n");

  const missing = runGuard(detect.run, "404");
  assert.equal(missing.status, 0);
  assert.equal(missing.output, "release-draft=true\nrelease-exists=false\n");

  const stagePublished = runGuard(stageCheck.run, "false");
  assert.notEqual(stagePublished.status, 0);
  assert.match(stagePublished.stderr, /already published; refusing to overwrite live release assets/);
  assert.equal(stagePublished.output, "");

  const stageDraft = runGuard(stageCheck.run, "true");
  assert.equal(stageDraft.status, 0);
  assert.equal(stageDraft.output, "");

  const stageMissing = runGuard(stageCheck.run, "404");
  assert.notEqual(stageMissing.status, 0);
  assert.equal(stageMissing.output, "");
});
