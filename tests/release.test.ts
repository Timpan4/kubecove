import { retireNightlies } from "../scripts/open-releases";
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
	buildChangelogSection,
	releaseSubject,
	classifyReleaseSubjects,
	upsertChangelogSection,
} from "../scripts/release-notes";
import {
	assertMatchingReleaseVersions,
	assertVersionGreaterThanLatestTag,
	compareSemverVersions,
	computeNextReleaseVersion,
	shouldPrepareNightly,
	nightlyRetry,
	retrySnapshot,
	retirementTargets,
	latestReleaseTagVersionFromRefs,
	parseCargoPackageVersion,
	readWorkspaceReleaseVersions,
	updateWorkspaceReleaseVersions,
} from "../scripts/release-versions";

describe("release version helpers", () => {
	test("dispatches the release workflow from the release tag", () => {
		const tagWorkflow = readFileSync(".github/workflows/tag-release.yml", "utf8");

		expect(tagWorkflow).toContain("actions: write");
		expect(tagWorkflow).toContain("types: [closed]");
		expect(tagWorkflow).toContain("github.event.pull_request.merged == true");
		expect(tagWorkflow).toContain(
			"ref: $" + "{{ github.event.pull_request.merge_commit_sha }}",
		);
		expect(tagWorkflow).not.toContain("Find associated release PR");
		expect(tagWorkflow).toContain('gh workflow run release.yml --ref "$tag_name"');
	});

	test("runs native Nix builds without blocking a release", () => {
		const releaseWorkflow = readFileSync(".github/workflows/release.yml", "utf8").replaceAll("\r\n", "\n");
		const nixJob = releaseWorkflow.match(
			/\n {2}nix:\n[\s\S]*?(?=\n {2}verify:\n)/,
		)?.[0];
		const verifyJob = releaseWorkflow.match(
			/\n {2}verify:\n[\s\S]*?(?=\n {2}draft:\n)/,
		)?.[0];

		expect(nixJob).toBeDefined();
		expect(nixJob).toContain("platform: ubuntu-latest");
		expect(nixJob).toContain("platform: ubuntu-24.04-arm");
		expect(nixJob).toContain("nix build .#kubecove");
		expect(nixJob).toContain("continue-on-error: true");
		expect(nixJob).toMatch(
			/^[ \t]+uses: cachix\/install-nix-action@[a-f0-9]{40}(?:[ \t]+#.*)?[ \t]*\r?$/m,
		);
		expect(nixJob).not.toContain("timeout-minutes:");
		expect(verifyJob).not.toContain("- nix");
		expect(verifyJob).not.toContain("NIX_RESULT:");
	});

	test("retains frontend and desktop Nix builds outside pull requests", () => {
		const ciWorkflow = readFileSync(".github/workflows/ci.yml", "utf8").replaceAll("\r\n", "\n");
		const nixJob = ciWorkflow.match(
			/\n {2}nix:\n[\s\S]*?(?=\n {2}check:\n)/,
		)?.[0];
		const checkJob = ciWorkflow.match(/\n {2}check:\n[\s\S]*$/)?.[0];

		expect(nixJob).toBeDefined();
		expect(nixJob).toContain("nix build .#frontend .#kubecove");
		expect(nixJob).toMatch(
			/^[ \t]+uses: cachix\/install-nix-action@[a-f0-9]{40}(?:[ \t]+#.*)?[ \t]*\r?$/m,
		);
		expect(checkJob).toContain("- nix");
		expect(checkJob).toContain("NIX_RESULT: $" + "{{ needs.nix.result }}");
		expect(checkJob).toContain('verify_result "$' + '{NIX_REQUIRED}" "$' + '{NIX_RESULT}"');
	});

	test("runs ordinary diff-based PR checks on release branches regardless of labels", () => {
		const ciWorkflow = readFileSync(".github/workflows/ci.yml", "utf8").replaceAll("\r\n", "\n");
		const codspeedWorkflow = readFileSync(".github/workflows/codspeed.yml", "utf8").replaceAll("\r\n", "\n");

		for (const workflow of [ciWorkflow, codspeedWorkflow]) {
			expect(workflow).toContain("pull_request:\n    types: [opened, synchronize, reopened]");
			expect(workflow).toContain("needs.changes.outputs.frontend");
			expect(workflow).toContain("needs.changes.outputs.rust");
			expect(workflow).not.toContain("github.event.pull_request.labels");
			expect(workflow).not.toContain("release/app-v");
		}
	});

	test("reads the package version from Cargo.toml", () => {
		expect(
			parseCargoPackageVersion(`
[package]
name = "kubecove"
version = "0.1.0"
description = "A context-first desktop workspace for Kubernetes operations"

[dependencies]
example = "9.9.9"
`),
		).toBe("0.1.0");
	});

	test("ignores dependency versions before returning Cargo.toml package version", () => {
		expect(
			parseCargoPackageVersion(`
[workspace.dependencies]
example = "9.9.9"

[package]
name = "kubecove"
version = "0.2.0"
`),
		).toBe("0.2.0");
	});

	test("parses CRLF Cargo.toml package versions", () => {
		expect(
			parseCargoPackageVersion(
				'[package]\r\nname = "kubecove"\r\nversion = "0.1.0"\r\n',
			),
		).toBe("0.1.0");
	});

	test("fails when Cargo.toml package version is missing", () => {
		expect(() =>
			parseCargoPackageVersion(`
[package]
name = "kubecove"

[dependencies]
example = "9.9.9"
`),
		).toThrow("Cargo.toml is missing package version.");
	});

	test("fails when package and Cargo versions differ", () => {
		expect(() =>
			assertMatchingReleaseVersions({
				packageVersion: "0.1.0",
				cargoVersion: "0.2.0",
			}),
		).toThrow("Release versions must match");
	});

	test("orders semver versions without string sorting mistakes", () => {
		expect(compareSemverVersions("0.10.0", "0.2.0")).toBe(1);
		expect(compareSemverVersions("1.0.0", "1.0.0-rc.1")).toBe(1);
		expect(compareSemverVersions("1.0.0-beta.2", "1.0.0-beta.10")).toBe(-1);
		expect(compareSemverVersions("1.0.0-rc-2", "1.0.0-rc-10")).toBe(1);
	});

	test("computes patch, minor, and major release bumps", () => {
		expect(computeNextReleaseVersion("0.4.2", "patch")).toBe("0.4.3");
		expect(computeNextReleaseVersion("0.4.2", "minor")).toBe("0.5.0");
		expect(computeNextReleaseVersion("0.4.2", "major")).toBe("1.0.0");
	});

	test("finds the latest app release version from git tag refs", () => {
		const refs = [
			"abc123\trefs/tags/app-v0.1.0",
			"def456\trefs/tags/app-v0.10.0",
			"fed321\trefs/tags/app-v0.10.0^{}",
			"aaa111\trefs/tags/not-app-v9.9.9",
		].join("\n");

		expect(latestReleaseTagVersionFromRefs(refs)).toBe("0.10.0");
	});

	test("requires release versions to be newer than the latest app tag", () => {
		expect(() =>
			assertVersionGreaterThanLatestTag("0.2.0", "0.2.0", "target version"),
		).toThrow("must be greater than latest release tag");
		expect(() =>
			assertVersionGreaterThanLatestTag("0.2.1", "0.2.0", "target version"),
		).not.toThrow();
	});

	test("updates all release workspaces and selects the consolidated GPUI identity", () => {
		const version = "0.16.0";
		const root = mkdtempSync(join(tmpdir(), "kubecove-release-"));
		mkdirSync(join(root, "rust"), { recursive: true });
		writeFileSync(
			join(root, "package.json"),
			'{\n  "name": "kubecove",\n  "version": "0.1.0"\n}\n',
		);
		writeFileSync(
			join(root, "rust", "Cargo.toml"),
			'[package]\nname = "kubecove"\nversion = "0.1.0"\n\n[dependencies]\nexample = "9.9.9"\n',
		);
		writeFileSync(
			join(root, "rust", "Cargo.lock"),
			'[[package]]\nname = "kubecove"\nversion = "0.1.0"\n',
		);

		mkdirSync(join(root, "rust", "server"), { recursive: true });
		writeFileSync(join(root, "rust", "server", "Cargo.toml"), '[package]\nname = "kubecove-server"\nversion = "0.1.0"\n');
		writeFileSync(join(root, "rust", "server", "Cargo.lock"), '[[package]]\nname = "kubecove"\nversion = "0.1.0"\n\n[[package]]\nname = "kubecove-server"\nversion = "0.1.0"\n');
		mkdirSync(join(root, "rust", "gpui"), { recursive: true });
		writeFileSync(join(root, "rust", "gpui", "Cargo.toml"), '[workspace]\nresolver = "2"\n\n[package]\nname = "kubecove-gpui"\nversion = "0.1.0"\n\n[package.metadata.packager]\nproductName = "KubeCove GPUI"\nidentifier = "com.timpan.kubecove.gpui"\n');
		writeFileSync(join(root, "rust", "gpui", "Cargo.lock"), '[[package]]\nname = "kubecove"\nversion = "0.1.0"\n\n[[package]]\nname = "kubecove-gpui"\nversion = "0.1.0"\n');

		const updated = updateWorkspaceReleaseVersions(version, root);
		const packager = Bun.TOML.parse(readFileSync(join(root, "rust/gpui/Cargo.toml"), "utf8")).package.metadata.packager;
		expect(packager.productName).toBe("KubeCove");
		expect(packager.identifier).toBe("com.timpan.kubecove");
		expect(updated).toEqual(readWorkspaceReleaseVersions(root));
		assertMatchingReleaseVersions(updated);

		expect(JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version).toBe(version);
		expect(readFileSync(join(root, "rust", "Cargo.toml"), "utf8")).toContain(`version = "${version}"`);
		expect(readFileSync(join(root, "rust", "Cargo.lock"), "utf8")).toContain(`version = "${version}"`);
		expect(readFileSync(join(root, "rust", "server", "Cargo.toml"), "utf8")).toContain(`version = "${version}"`);
		expect(readFileSync(join(root, "rust", "server", "Cargo.lock"), "utf8")).not.toContain('version = "0.1.0"');
		// The GPUI updater compares its crate version with the release manifest.
		expect(readFileSync(join(root, "rust", "gpui", "Cargo.toml"), "utf8")).toContain(`version = "${version}"`);
		expect(readFileSync(join(root, "rust", "gpui", "Cargo.lock"), "utf8")).not.toContain('version = "0.1.0"');
		expect(readWorkspaceReleaseVersions(root).cargoVersion).toBe(version);
		writeFileSync(join(root, "rust", "gpui", "Cargo.toml"), '[package]\nname = "kubecove-gpui"\nversion = "0.1.0"\n');
		expect(() => readWorkspaceReleaseVersions(root)).toThrow("Backend and GPUI client package versions must match.");
	});

	test("fails a bump when Cargo.lock is missing the kubecove package", () => {
		const root = mkdtempSync(join(tmpdir(), "kubecove-release-"));
		mkdirSync(join(root, "rust"), { recursive: true });
		writeFileSync(
			join(root, "package.json"),
			'{\n  "name": "kubecove",\n  "version": "0.1.0"\n}\n',
		);
		writeFileSync(
			join(root, "rust", "Cargo.toml"),
			'[package]\nname = "kubecove"\nversion = "0.1.0"\n',
		);
		writeFileSync(
			join(root, "rust", "Cargo.lock"),
			'[[package]]\nname = "other"\nversion = "0.1.0"\n',
		);

		expect(() => updateWorkspaceReleaseVersions("0.2.0", root)).toThrow(
			'rust/Cargo.lock is missing [[package]] entry with name = "kubecove".',
		);
	});

	test("rejects a non-object package.json without modifying it", () => {
		const root = mkdtempSync(join(tmpdir(), "kubecove-release-"));
		mkdirSync(join(root, "rust"), { recursive: true });
		const originalPackage = "[]\n";
		writeFileSync(join(root, "package.json"), originalPackage);
		writeFileSync(
			join(root, "rust", "Cargo.toml"),
			'[package]\nname = "kubecove"\nversion = "0.1.0"\n',
		);

		expect(() => updateWorkspaceReleaseVersions("0.2.0", root)).toThrow(
			"must contain a JSON object.",
		);
		expect(readFileSync(join(root, "package.json"), "utf8")).toBe(originalPackage);
	});

	test("rejects missing packager identifier before changing any release file", () => {
		const root = mkdtempSync(join(tmpdir(), "kubecove-release-"));
		const files = {
			"package.json": '{"version":"0.15.1"}\n',
			"rust/Cargo.toml": '[package]\nname = "kubecove"\nversion = "0.15.1"\n',
			"rust/Cargo.lock": '[[package]]\nname = "kubecove"\nversion = "0.15.1"\n',
			"rust/server/Cargo.toml": '[package]\nname = "kubecove-server"\nversion = "0.15.1"\n',
			"rust/server/Cargo.lock": '[[package]]\nname = "kubecove"\nversion = "0.15.1"\n\n[[package]]\nname = "kubecove-server"\nversion = "0.15.1"\n',
			"rust/gpui/Cargo.toml": '[package]\nname = "kubecove-gpui"\nversion = "0.15.1"\n\n[package.metadata.packager]\nproductName = "KubeCove GPUI"\n',
			"rust/gpui/Cargo.lock": '[[package]]\nname = "kubecove"\nversion = "0.15.1"\n\n[[package]]\nname = "kubecove-gpui"\nversion = "0.15.1"\n',
		};
		try {
			for (const directory of ["rust/server", "rust/gpui"]) {
				mkdirSync(join(root, directory), { recursive: true });
			}
			for (const [path, contents] of Object.entries(files)) {
				writeFileSync(join(root, path), contents);
			}
			expect(() => updateWorkspaceReleaseVersions("0.16.0", root)).toThrow("is missing package.metadata.packager.identifier");
			for (const [path, contents] of Object.entries(files)) {
				expect(readFileSync(join(root, path), "utf8")).toBe(contents);
			}
		} finally {
			rmSync(root, { recursive: true });
		}
	});

	test("nightly patches need new commits on a published baseline", () => {
		expect(shouldPrepareNightly("0.17.1", "0.17.1", "app-v0.17.1", false, false)).toBe(false);
		expect(shouldPrepareNightly("0.17.1", "0.17.1", "app-v0.17.1", true, false)).toBe(true);
		expect(shouldPrepareNightly("0.17.1", "0.17.1", "app-v0.17.1", true, true)).toBe(false);
		expect(() => shouldPrepareNightly("0.17.2", "0.17.2", "app-v0.17.1", true, false)).toThrow();
		expect(() => shouldPrepareNightly("0.17.2", "0.17.1", "app-v0.17.1", true, false)).toThrow();
	});

	test("keeps plain PR titles, curated notes and grouped dependency updates", () => {
		const notes = buildChangelogSection("0.17.2", "2026-12-13", [
			"Add filters to the command palette (#910)",
			"Restore the map and table split (#911)",
			"chore(deps): bump bits-ui (#895)",
			"chore(deps): bump the cargo group (#908)",
			"docs: release instructions (#909)",
		]);
		expect(notes).toContain("### Added\n\n- Add filters to the command palette (#910).");
		expect(notes).toContain("### Fixed\n\n- Restore the map and table split (#911).");
		expect(notes).toContain("2 dependency updates (#895, #908)");
		expect(notes).toContain("Release instructions (#909).");
		expect(releaseSubject("Rework search (#91)", "Release-note: feat: Filter pods by owner")).toBe("feat: Filter pods by owner (#91)");
	});

	test("preserves ordinary words at the start of curated notes", () => {
		const notes = classifyReleaseSubjects([
			releaseSubject("Rewrite logging (#42)", "Release-note: Build logs now stream live"),
			"Test results include the namespace",
			"build(linux): refresh packaging",
			"docs: update the guide",
		]);
		expect(notes.improved).toEqual(["Build logs now stream live (#42).", "Test results include the namespace."]);
		expect(notes.release).toEqual(["Refresh packaging.", "Update the guide."]);
	});

	test("classifies release notes from existing commit prefixes", () => {
		const sections = classifyReleaseSubjects([
			"✨ feat kubeconfig env var selection (#291)",
			"🐛 fix saved forward kubeconfig matching",
			"🚀 Improve GitHub Actions dependency caching",
			"🔧 chore dependency refresh",
			"🔧 Prepare KubeCove v0.4.2 release",
		]);

		expect(sections.added).toEqual(["Kubeconfig env var selection (#291)."]);
		expect(sections.fixed).toEqual(["Saved forward kubeconfig matching."]);
		expect(sections.improved).toEqual(["Improve GitHub Actions dependency caching."]);
		expect(sections.release).toEqual(["Prepare KubeCove v0.4.2 release."]);
	});

	test("inserts and replaces generated changelog sections", () => {
		const current = [
			"# Changelog",
			"",
			"All notable KubeCove beta releases are documented here.",
			"",
			"## 0.4.1 - 2026-06-01",
			"",
			"### Fixed",
			"",
			"- Existing bug fix.",
			"",
		].join("\n");
		const section = buildChangelogSection("0.4.2", "2026-06-04", [
			"✨ feat add release PR automation",
			"🐛 fix release tag validation",
		]);

		const inserted = upsertChangelogSection(current, "0.4.2", section);
		expect(inserted).toContain("## 0.4.2 - 2026-06-04\n### Added");
		expect(inserted.indexOf("## 0.4.2")).toBeLessThan(inserted.indexOf("## 0.4.1"));

		const replaced = upsertChangelogSection(inserted, "0.4.2", buildChangelogSection("0.4.2", "2026-06-05", []));
		expect(replaced).toContain("## 0.4.2 - 2026-06-05");
		expect(replaced).not.toContain("add release PR automation");
	});
});

describe("nightly release recovery", () => {
	const sha = "a".repeat(40);
	const candidate = {
		number: 919, draft: false, state: "open", title: "🔧 release KubeCove v0.17.2",
		head: { ref: "release/app-v0.17.2-nightly-123-1", sha, repo: { full_name: "a/b" } },
		base: { ref: "main", repo: { full_name: "a/b" } }, labels: [{ name: "release" }],
		body: `Release notes\n<!-- nightly-release:${sha} -->`,
	};
	test("a failed attempt can be replaced even when main advanced", () => {
		expect(nightlyRetry([candidate], "0.17.2")).toEqual({ number: 919, sha });
		expect(nightlyRetry([], "0.17.2")).toBeUndefined();
	});
	test("leave manual, edited, ambiguous and unrelated releases alone", () => {
		for (const change of [{ draft: true }, { state: "closed" }, { labels: [] }, { body: "" },
			{ title: "manual" }, { head: { ...candidate.head, ref: "release/app-v0.17.2" } },
			{ head: { ...candidate.head, sha: "b".repeat(40) } },
			{ head: { ...candidate.head, repo: { full_name: "fork/b" } } }]) {
			expect(nightlyRetry([{ ...candidate, ...change }], "0.17.2")).toBeUndefined();
		}
		expect(nightlyRetry([candidate, candidate], "0.17.2")).toBeUndefined();
		expect(nightlyRetry([candidate], "0.17.3")).toBeUndefined();
	});
});

test("interrupted cleanup can retry both older nightlies without retiring the replacement", () => {
	const attempt = (number: number) => ({
		number, draft: false, state: "open", title: "🔧 release KubeCove v0.17.2",
		head: { ref: `release/app-v0.17.2-nightly-${number}-1`, sha: "a".repeat(40), repo: { full_name: "a/b" } },
		base: { ref: "main", repo: { full_name: "a/b" } }, labels: [{ name: "release" }],
		body: `<!-- nightly-release:${"a".repeat(40)} -->`,
	});
	const old = [attempt(1), attempt(2)];
	const expected = retrySnapshot(old, "0.17.2");
	expect(expected).toBeTruthy();
	expect(retrySnapshot([...old].reverse(), "0.17.2")).toBe(expected);
	expect(retrySnapshot([...old, { ...attempt(3), draft: true }], "0.17.2")).toBeUndefined();
	const next = attempt(3);
	const replacement = { number: 3, sha: next.head.sha, branch: next.head.ref };
	expect(retirementTargets([...old, next], "0.17.2", expected, replacement)).toEqual([1, 2]);
	expect(() => retirementTargets(old, "0.17.2", expected, replacement)).toThrow();
	expect(() => retirementTargets([...old, next], "0.17.2", expected, { ...replacement, sha: "changed" })).toThrow();
	expect(() => retirementTargets([{ ...attempt(1), draft: true }, attempt(2), next], "0.17.2", expected, replacement)).toThrow();

	for (const edit of ["none", "predecessor", "replacement"]) {
		let open = [attempt(1), attempt(2), attempt(3)];
		const closed: number[] = [];
		const cleanup = () => retireNightlies("0.17.2", expected, replacement, () => open, number => {
			closed.push(number);
			open = open.filter(pull => pull.number !== number);
			if (edit !== "none") {
				const changed = edit === "predecessor" ? 2 : 3;
				for (const pull of open) {
					if (pull.number === changed) pull.head.sha = "b".repeat(40);
				}
			}
		});
		if (edit === "none") {
			cleanup();
			expect(closed).toEqual([1, 2]);
		} else {
			expect(cleanup).toThrow();
			expect(closed).toEqual([1]);
		}
	}
});
