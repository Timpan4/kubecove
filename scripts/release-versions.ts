import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { desktopReleaseChannel } from "./desktop-release-channel.mjs";

export const RELEASE_TAG_PREFIX = "app-v";

// Separate Cargo workspaces that ship with the app version. Each lockfile also
// pins the path-dependent `kubecove` crate, so both entries move together.
const SIDE_WORKSPACES = [
	{ directory: "server", label: "server", packageName: "kubecove-server" },
	{ directory: "gpui", label: "GPUI client", packageName: "kubecove-gpui" },
] as const;

export type ReleaseVersions = {
	packageVersion: string;
	cargoVersion: string;
};

export type ReleaseBump = "patch" | "minor" | "major";

export function computeNextReleaseVersion(
	latestVersion: string,
	bump: ReleaseBump,
): string {
	const parsed = parseSemver(latestVersion);

	if (bump === "major") return `${parsed.major + 1}.0.0`;
	if (bump === "minor") return `${parsed.major}.${parsed.minor + 1}.0`;
	return `${parsed.major}.${parsed.minor}.${parsed.patch + 1}`;
}

export function readWorkspaceReleaseVersions(root = "."): ReleaseVersions {
	return readReleaseVersions((path) => {
		const fullPath = join(root, path);
		return existsSync(fullPath) ? readFileSync(fullPath, "utf8") : undefined;
	});
}

export function readReleaseVersions(read: (path: string) => string | undefined, source = ""): ReleaseVersions {
	const required = (path: string) => {
		const content = read(path);
		if (content === undefined) throw new Error(`Missing release manifest ${source}${path}.`);
		return content;
	};
	// SAFETY: release metadata only reads optional `version`, validated by `requireVersion` before use.
	const packageJson = JSON.parse(required("package.json")) as { version?: string };
	const cargoPath = "rust/Cargo.toml";
	const cargoVersion = parseCargoPackageVersion(required(cargoPath), source + cargoPath);
	for (const { directory, label } of SIDE_WORKSPACES) {
		const path = `rust/${directory}/Cargo.toml`;
		const manifest = read(path);
		if (manifest === undefined) continue;
		const version = parseCargoPackageVersion(manifest, source + path);
		if (version !== cargoVersion) {
			throw new Error(`Backend and ${label} package versions must match. ${source}${cargoPath}: ${cargoVersion}, ${source}${path}: ${version}.`);
		}
	}

	return {
		packageVersion: requireVersion(`${source}package.json`, packageJson.version),
		cargoVersion,
	};
}

export function parseCargoPackageVersion(
	contents: string,
	source = "Cargo.toml",
): string {
	let inPackageSection = false;

	for (const line of contents.split(/\r?\n/)) {
		const trimmed = line.trim();
		const section = trimmed.match(/^\[([^\]]+)\]$/);

		if (section) {
			inPackageSection = section[1] === "package";
			continue;
		}

		if (!inPackageSection) continue;

		const version = trimmed.match(/^version\s*=\s*"([^"]+)"/);
		if (version) return requireVersion(source, version[1]);
	}

	throw new Error(`${source} is missing package version.`);
}

export function requireVersion(source: string, version: string | undefined): string {
	if (!version) throw new Error(`${source} is missing a version.`);
	if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
		throw new Error(`${source} version must be semver-like. Found: ${version}`);
	}
	return version;
}

export function assertMatchingReleaseVersions(versions: ReleaseVersions): void {
	const { packageVersion, cargoVersion } = versions;

	if (packageVersion === cargoVersion) return;

	throw new Error(
		[
			"Release versions must match:",
			`  package.json: ${packageVersion}`,
			`  rust/Cargo.toml: ${cargoVersion}`,
		].join("\n"),
	);
}

export function compareSemverVersions(left: string, right: string): number {
	const a = parseSemver(left);
	const b = parseSemver(right);
	const coreCompare =
		compareNumber(a.major, b.major) ||
		compareNumber(a.minor, b.minor) ||
		compareNumber(a.patch, b.patch);
	if (coreCompare !== 0) return coreCompare;
	return comparePrerelease(a.prerelease, b.prerelease);
}

export function assertVersionGreaterThanLatestTag(
	version: string,
	latestTagVersion: string | null,
	source = "release version",
): void {
	requireVersion(source, version);
	if (!latestTagVersion) return;
	requireVersion("latest release tag", latestTagVersion);
	if (compareSemverVersions(version, latestTagVersion) > 0) return;

	throw new Error(
		`${source} ${version} must be greater than latest release tag ${RELEASE_TAG_PREFIX}${latestTagVersion}.`,
	);
}

export function releaseTagVersionFromRef(ref: string): string | null {
	const tagName = ref
		.trim()
		.replace(/\^\{\}$/, "")
		.split("/")
		.at(-1);
	if (!tagName?.startsWith(RELEASE_TAG_PREFIX)) return null;
	const version = tagName.slice(RELEASE_TAG_PREFIX.length);
	return /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)
		? version
		: null;
}

export function latestReleaseTagVersionFromRefs(refs: string): string | null {
	const versions = refs
		.split(/\r?\n/)
		.map((line) => line.trim().split(/\s+/).at(-1) ?? "")
		.map(releaseTagVersionFromRef)
		.filter((version): version is string => Boolean(version));

	return versions.reduce<string | null>(
		(latest, version) =>
			latest === null || compareSemverVersions(version, latest) > 0
				? version
				: latest,
		null,
	);
}

export function updateWorkspaceReleaseVersions(
	version: string,
	root = ".",
): ReleaseVersions {
	const targetVersion = requireVersion("target version", version);
	const packagePath = join(root, "package.json");
	const cargoPath = join(root, "rust", "Cargo.toml");
	const cargoLockPath = join(root, "rust", "Cargo.lock");

	const channel = existsSync(join(root, "rust", "gpui", "Cargo.toml"))
		? desktopReleaseChannel(targetVersion)
		: undefined;
	const parsed: unknown = JSON.parse(readFileSync(packagePath, "utf8"));
	if (Object.prototype.toString.call(parsed) !== "[object Object]") {
		throw new Error(`${packagePath} must contain a JSON object.`);
	}
	// SAFETY: the check above verified a JSON object; the writer only sets version.
	const packageJson = parsed as { version?: string };
	packageJson.version = targetVersion;
	const updates = [{ path: packagePath, contents: `${JSON.stringify(packageJson, null, 2)}\n` }];

	const cargoToml = readFileSync(cargoPath, "utf8");
	updates.push({
		path: cargoPath,
		contents: replaceCargoField(cargoToml, "package", "version", targetVersion, cargoPath),
	});

	if (existsSync(cargoLockPath)) {
		const cargoLock = readFileSync(cargoLockPath, "utf8");
		updates.push({ path: cargoLockPath, contents: replaceCargoLockPackageVersion(cargoLock, targetVersion) });
	}
	for (const { directory, packageName } of SIDE_WORKSPACES) {
		const manifestPath = join(root, "rust", directory, "Cargo.toml");
		if (!existsSync(manifestPath)) continue;
		let contents = replaceCargoField(readFileSync(manifestPath, "utf8"), "package", "version", targetVersion, manifestPath);
		if (directory === "gpui" && channel) {
			const section = "package.metadata.packager";
			contents = replaceCargoField(contents, section, "productName", channel.product, manifestPath);
			contents = replaceCargoField(contents, section, "identifier", channel.identifier, manifestPath);
		}
		updates.push({ path: manifestPath, contents });
		const lockPath = join(root, "rust", directory, "Cargo.lock");
		if (existsSync(lockPath)) {
			const lock = replaceCargoLockPackageVersion(readFileSync(lockPath, "utf8"), targetVersion, "kubecove", lockPath);
			updates.push({ path: lockPath, contents: replaceCargoLockPackageVersion(lock, targetVersion, packageName, lockPath) });
		}
	}

	for (const { path, contents } of updates) {
		writeFileSync(path, contents);
	}

	return {
		packageVersion: targetVersion,
		cargoVersion: targetVersion,
	};
}

function replaceCargoField(contents: string, section: string, field: string, value: string, source: string): string {
	const lines = contents.split(/(\r?\n)/);
	let active = false;
	for (let index = 0; index < lines.length; index += 2) {
		const line = lines[index] ?? "";
		const header = line.trim().match(/^\[([^\]]+)\]$/);
		if (header) active = header[1] === section;
		if (!active) continue;
		const assignment = line.match(/^(\s*(\w+)\s*=\s*)"[^"]*"(.*)$/);
		if (assignment?.[2] === field) {
			lines[index] = assignment[1] + JSON.stringify(value) + assignment[3];
			return lines.join("");
		}
	}
	throw new Error(source + " is missing " + section + "." + field);
}

function replaceCargoLockPackageVersion(
	contents: string,
	version: string,
	packageName = "kubecove",
	source = "rust/Cargo.lock",
): string {
	const packageHeader = `name = "${packageName}"`;
	const lines = contents.split(/(\r?\n)/);

	for (let index = 0; index < lines.length; index += 2) {
		const line = lines[index] ?? "";
		if (line.trim() !== packageHeader) continue;

		for (let cursor = index + 2; cursor < lines.length; cursor += 2) {
			const nextLine = lines[cursor] ?? "";
			if (nextLine.trim().startsWith('[[package]]')) break;
			if (/^\s*version\s*=\s*"[^"]+"/.test(nextLine)) {
				lines[cursor] = nextLine.replace(
					/^(\s*version\s*=\s*)"[^"]+"/,
					`$1"${version}"`,
				);
				return lines.join("");
			}
		}
	}

	throw new Error(
		`${source} is missing [[package]] entry with name = "${packageName}".`,
	);
}

function compareNumber(left: number, right: number): number {
	return left === right ? 0 : left > right ? 1 : -1;
}

function parseSemver(version: string) {
	const cleanVersion = requireVersion("semver", version).split("+")[0] ?? version;
	const hyphenIndex = cleanVersion.indexOf("-");
	const core =
		hyphenIndex === -1 ? cleanVersion : cleanVersion.slice(0, hyphenIndex);
	const prereleaseText =
		hyphenIndex === -1 ? undefined : cleanVersion.slice(hyphenIndex + 1);
	const [major, minor, patch] = (core ?? "").split(".").map(Number);
	return {
		major,
		minor,
		patch,
		prerelease: prereleaseText ? prereleaseText.split(".") : [],
	};
}

function comparePrerelease(left: string[], right: string[]): number {
	if (left.length === 0 && right.length === 0) return 0;
	if (left.length === 0) return 1;
	if (right.length === 0) return -1;

	const maxLength = Math.max(left.length, right.length);
	for (let index = 0; index < maxLength; index += 1) {
		const a = left[index];
		const b = right[index];
		if (a === undefined) return -1;
		if (b === undefined) return 1;
		if (a === b) continue;

		const aNumber = /^\d+$/.test(a) ? Number(a) : null;
		const bNumber = /^\d+$/.test(b) ? Number(b) : null;
		if (aNumber !== null && bNumber !== null) {
			return compareNumber(aNumber, bNumber);
		}
		if (aNumber !== null) return -1;
		if (bNumber !== null) return 1;
		return a.localeCompare(b) > 0 ? 1 : -1;
	}

	return 0;
}

export function shouldPrepareNightly(
	workspace: string,
	latestTag: string | null,
	publishedTag: string,
	hasChanges: boolean,
	openRelease: boolean,
): boolean {
	if (workspace !== latestTag || publishedTag !== RELEASE_TAG_PREFIX + workspace) {
		throw new Error("Main, the latest app tag and the published release disagree. Check Tag Release and Release before cutting another patch.");
	}
	return hasChanges && !openRelease;
}

export type ReleasePull = {
	number: number;
	state: string;
	draft: boolean;
	title: string;
	body: string | null;
	head: { ref: string; sha: string; repo: { full_name: string } };
	base: { ref: string; repo: { full_name: string } };
	labels: { name: string }[];
};

export function nightlyRetry(open: ReleasePull[], version: string) {
	const [pull] = open;
	if (open.length !== 1 || !pull || pull.state !== "open" || pull.draft ||
		pull.base.ref !== "main" || pull.head.repo.full_name !== pull.base.repo.full_name ||
		pull.title !== `🔧 release KubeCove v${version}` || !pull.labels.some(label => label.name === "release")) return;
	const prefix = `release/app-v${version}-nightly-`;
	const { ref, sha } = pull.head;
	if (!ref.startsWith(prefix) || !/^\d+-\d+$/.test(ref.slice(prefix.length)) ||
		!pull.body?.trimEnd().endsWith(`<!-- nightly-release:${sha} -->`)) return;
	return { number: pull.number, sha };
}

// A previous run may have opened a replacement and stopped before closing its predecessor.
export function retrySnapshot(open: ReleasePull[], version: string) {
	const entries: string[] = [];
	for (const pull of open) {
		const retry = nightlyRetry([pull], version);
		if (!retry) return undefined;
		entries.push(`${retry.number}:${retry.sha}`);
	}
	return entries.sort().join(",");
}

export type Replacement = { number: number; sha: string; branch: string };

export function retirementTargets(open: ReleasePull[], version: string, expected: string | undefined,
	replacement?: Replacement) {
	if (replacement) {
		const next = open.find(pull => pull.number === replacement.number);
		if (!next || next.head.ref !== replacement.branch || nightlyRetry([next], version)?.sha !== replacement.sha) {
			throw new Error("Replacement release is missing or changed.");
		}
	}
	const previous = open.filter(pull => pull.number !== replacement?.number);
	if (retrySnapshot(previous, version) !== (expected ?? "")) {
		throw new Error("Open releases changed during preparation. Leaving them untouched.");
	}
	return replacement ? previous.map(pull => pull.number) : [];
}
