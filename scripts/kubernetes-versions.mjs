// Run with Bun. Only data and documentation come out of discovery. No upstream
// program is executed here or in the job that writes the pull request.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const stable = /^1\.(\d+)\.\d+$/;
const minor = version => version.split(".").slice(0, 2).join(".");
const number = version => Number(version.split(".")[1]);
const order = (a, b) => Bun.semver.order(a, b);
const platforms = ["darwin-amd64", "darwin-arm64", "linux-amd64", "linux-arm64", "windows-amd64"];
const sha256 = /^[a-f0-9]{64}$/;

export async function refreshVersions(current, { latest, releases, kind, kubectlHash }) {
  assert.match(latest, stable);
  const next = structuredClone(current);
  const versions = Object.keys(current.envtest);
  const floor = number(versions[0]);
  assert.ok(number(latest) >= number(versions.at(-1)), "Upstream stable is behind the pinned window");
  const selected = new Map(versions.map(version => [minor(version), version]));
  for (const tag of Object.keys(releases)) {
    const version = tag.slice(1);
    if (!tag.startsWith("v") || !stable.test(version) || number(version) < floor || order(version, latest) > 0) continue;
    const old = selected.get(minor(version));
    if (!old || order(version, old) > 0) selected.set(minor(version), version);
  }
  next.envtest = {};
  for (const version of [...selected.values()].sort(order)) {
    assert.equal(number(version), floor + Object.keys(next.envtest).length, "Missing intermediate envtest minor");
    const file = `envtest-v${version}-linux-amd64.tar.gz`;
    const asset = releases[`v${version}`]?.[file];
    assert.equal(asset?.selfLink, `https://github.com/kubernetes-sigs/controller-tools/releases/download/envtest-v${version}/${file}`);
    assert.match(asset.hash, /^[a-f0-9]{128}$/);
    if (current.envtest[version]) assert.equal(asset.hash, current.envtest[version], `Checksum changed for ${file}`);
    next.envtest[version] = asset.hash;
  }

  assert.match(kind.tag_name, /^v\d+\.\d+\.\d+$/);
  assert.ok(!kind.draft && !kind.prerelease && order(kind.tag_name, current.kind.version) >= 0);
  // Read only the release's versioned node list, not examples in the prose.
  const nodes = [...kind.body.matchAll(/^[*-] v(1\.\d+\.\d+):\s+`(kindest\/node:v\1@sha256:[a-f0-9]{64})`/gm)];
  assert.ok(nodes.length, "No pinned Kind images in the release");
  for (const [, version, image] of nodes.sort(([, a], [, b]) => order(a, b))) {
    const key = minor(version);
    if (!selected.has(key) || number(version) < number(current.matrix[0]) || order(version, latest) > 0) continue;
    const old = next.images[key]?.split(/:v|@/)[1];
    if (old && order(version, old) < 0) continue;
    if (old === version) assert.equal(next.images[key], image, `Kind digest changed for ${version}`);
    next.images[key] = image;
    if (!next.matrix.includes(key)) next.matrix.push(key);
    if (!Object.keys(next.kubectl).some(client => Math.abs(number(client) - number(version)) <= 1)) {
      const checksums = {};
      for (const platform of platforms) {
        const hash = await kubectlHash(version, platform);
        assert.match(hash, sha256);
        checksums[platform] = hash;
      }
      next.kubectl[`v${version}`] = checksums;
    }
  }
  // Update the runner only with a node change. Retain all local and CI minors.
  if (JSON.stringify(current.images) !== JSON.stringify(next.images)) {
    const checksums = {};
    for (const platform of platforms) {
      const asset = kind.assets.find(asset => asset.name === `kind-${platform}`);
      assert.match(asset?.digest, /^sha256:[a-f0-9]{64}$/);
      checksums[platform] = asset.digest.slice(7);
    }
    if (current.kind.version === kind.tag_name) assert.deepEqual(checksums, current.kind.checksums);
    next.kind = { version: kind.tag_name, checksums };
  }
  return next;
}

const list = entries => new Intl.ListFormat("en").format(entries);
const range = entries => entries.length === 1 ? entries[0] : `${entries[0]} through ${entries.at(-1)}`;
export function supportText({ envtest, matrix }) {
  const versions = Object.keys(envtest).map(minor);
  const apiOnly = versions.filter(key => !matrix.includes(key));
  const pending = apiOnly.filter(key => number(key) > number(matrix.at(-1)));
  const lines = [
    `KubeCove supports Kubernetes **${range(versions)}**. We test per-user access against each real API server. From 1.38 we also test Fleet reads after removal of \`resource.k8s.io/v1beta1\`.`,
    "",
    `- **Full cluster validation** runs on ${list(matrix)} with workloads, networking and storage.`,
    `- **API server validation only** covers ${list(apiOnly)}.`,
  ];
  if (pending.length) lines.push(`- Kind validation is pending for ${list(pending)}.`);
  return lines.join("\n");
}

async function download(url) {
  const response = await fetch(url, { signal: AbortSignal.timeout(30000) });
  if (!response.ok) throw new Error(`${url} returned ${response.status}`);
  return (await response.text()).trim();
}

if (import.meta.main) {
  const file = "e2e/kubernetes-versions.json";
  const current = JSON.parse(readFileSync(file, "utf8"));
  const [stableTag, index, release] = await Promise.all([
    download("https://dl.k8s.io/release/stable.txt"),
    download("https://raw.githubusercontent.com/kubernetes-sigs/controller-tools/main/envtest-releases.yaml"),
    download("https://api.github.com/repos/kubernetes-sigs/kind/releases/latest"),
  ]);
  const next = await refreshVersions(current, {
    latest: stableTag.replace(/^v/, ""), releases: Bun.YAML.parse(index).releases, kind: JSON.parse(release),
    kubectlHash: (version, platform) => download(`https://dl.k8s.io/release/v${version}/bin/${platform.replace("-", "/")}/kubectl${platform.startsWith("windows") ? ".exe" : ""}.sha256`),
  });
  const result = `${JSON.stringify(next, null, 2)}\n`;
  const section = /<!-- kubernetes-versions -->[\s\S]*?<!-- \/kubernetes-versions -->/g;
  for (const path of ["docs/decisions/0011-rolling-kubernetes-support.md", "docs/wiki/Install-and-Update.md"]) {
    const text = readFileSync(path, "utf8");
    assert.equal(text.match(section)?.length, 1, `Expected one version section in ${path}`);
    writeFileSync(path, text.replace(section, `<!-- kubernetes-versions -->\n${supportText(next)}\n<!-- /kubernetes-versions -->`));
  }
  writeFileSync(file, result);
  console.log(supportText(next));
}
