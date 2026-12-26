// Builds tools/helm-engine into rust/bin, beside the other sidecars, and checks its digest:
//   node scripts/helm-engine.mjs [rust-target]
// After a change to the helper, its dependencies or its toolchain, rewrite the licenses and the
// digests of every target:
//   node scripts/helm-engine.mjs --update
// --check builds every target and fails when either is outdated.
// The binaries are not committed. The build is reproducible, so the committed digests cover them.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const targets = {
  "aarch64-apple-darwin": ["darwin", "arm64"],
  "aarch64-unknown-linux-gnu": ["linux", "arm64"],
  "x86_64-apple-darwin": ["darwin", "amd64"],
  "x86_64-pc-windows-msvc": ["windows", "amd64"],
  "x86_64-unknown-linux-gnu": ["linux", "amd64"],
};
const root = dirname(dirname(fileURLToPath(import.meta.url)));
const source = join(root, "tools/helm-engine");
const directory = join(root, "rust/bin");
const digests = join(directory, "helm-engine.sha256");
const notices = join(source, "LICENSES.txt");
const toolchain = /^toolchain (\S+)$/m.exec(readFileSync(join(source, "go.mod"), "utf8"))[1];
const host = [
  process.platform === "win32" ? "windows" : process.platform,
  process.arch === "x64" ? "amd64" : process.arch,
].join("/");

function environment([os, architecture]) {
  const env = { ...process.env, CGO_ENABLED: "0", GOENV: "off", GOTOOLCHAIN: toolchain, GOOS: os, GOARCH: architecture };
  // Each of these changes the binary.
  for (const name of ["GOAMD64", "GOARM64", "GOEXPERIMENT", "GOFIPS140", "GOFLAGS", "GOWORK"]) delete env[name];
  return env;
}

const fileName = (target) => `helm-engine-${target}${target.includes("windows") ? ".exe" : ""}`;

function build(target) {
  const output = join(directory, fileName(target));
  mkdirSync(directory, { recursive: true });
  execFileSync(
    "go",
    ["build", "-mod=readonly", "-trimpath", "-buildvcs=false", "-ldflags=-s -w -buildid=", "-o", output, "."],
    { cwd: source, env: environment(targets[target]), stdio: "inherit" },
  );
  return `${createHash("sha256").update(readFileSync(output)).digest("hex")}  ${fileName(target)}`;
}

const allDigests = () => `${Object.keys(targets).map(build).join("\n")}\n`;

/** The helper carries the licenses of what it links, so they ship wherever it does. */
function licenses() {
  const modules = new Map();
  const format = "{{with .Module}}{{if not .Main}}{{.Path}} {{.Version}}\t{{.Dir}}{{end}}{{end}}";
  for (const target of Object.values(targets)) {
    const listed = execFileSync("go", ["list", "-deps", "-f", format, "."], { cwd: source, env: environment(target), encoding: "utf8" });
    for (const line of listed.split("\n").filter(Boolean)) modules.set(...line.split("\t"));
  }
  const goRoot = execFileSync("go", ["env", "GOROOT"], { cwd: source, env: environment(["linux", "amd64"]), encoding: "utf8" }).trim();
  modules.set(`Go ${toolchain}`, goRoot);
  const sections = [...modules].sort(([left], [right]) => (left < right ? -1 : 1)).map(([name, path]) => {
    const files = readdirSync(path).filter((file) => /^(licen[cs]e|notice|copying)/i.test(file)).sort();
    if (!files.length) throw new Error(`${name} has no license file`);
    return [`==== ${name}`, ...files.map((file) => readFileSync(join(path, file), "utf8").replace(/[ \t\r]+$/gm, "").trim())].join("\n\n");
  });
  return `${sections.join("\n\n")}\n`;
}

const [argument] = process.argv.slice(2);
if (argument === "--update") {
  writeFileSync(notices, licenses());
  writeFileSync(digests, allDigests());
  console.log(readFileSync(digests, "utf8"));
} else if (argument === "--check") {
  for (const [path, current] of [[notices, licenses()], [digests, allDigests()]]) {
    if (readFileSync(path, "utf8").replaceAll("\r\n", "\n") !== current) {
      throw new Error(`${relative(root, path)} is outdated. Run: node scripts/helm-engine.mjs --update\n${path === digests ? current : ""}`);
    }
  }
  console.log("The Helm engine digests and licenses are current.");
} else {
  const target = argument ?? Object.keys(targets).find((name) => targets[name].join("/") === host);
  if (!Object.hasOwn(targets, target ?? "")) throw new Error(`No Helm engine for ${target ?? host}`);
  const digest = build(target);
  if (!readFileSync(digests, "utf8").split(/\r?\n/).includes(digest)) {
    throw new Error(`${digest} is not in rust/bin/helm-engine.sha256. After an intended change run: node scripts/helm-engine.mjs --update`);
  }
  if (targets[target].join("/") === host) execFileSync(join(directory, fileName(target)), ["version"], { stdio: "inherit" });
  console.log(digest);
}
