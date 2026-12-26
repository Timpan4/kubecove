import { readFileSync } from "node:fs";

const rules = {
	duplicateStatus: /<Badge\s+variant=\{(?:statusBadgeVariant|toneBadgeVariant)\(([^)]+)\)\}\s+class=\{(?:statusBadgeClass|compactToneBadgeClass)\(\1\)\}>/g,
	control: /<(?:button|input|textarea|select|dialog)(?=[\s/>])/g,
	color: /#[\da-fA-F]{6}(?:[\da-fA-F]{2})?\b|\brgba?\(\s*(?:0x[\da-fA-F]+|\d+)/g,
	size: /\b(?:text|rounded|p[xy]?|gap)-\[\d+(?:\.\d+)?(?:px|rem)\]/g,
	health: /<(?:Badge|span)\b[^>]*>\s*(?:Healthy|Needs attention|Degraded)\s*<|(?:status_badge|outline_badge)\([^)]*"(?:Healthy|Needs attention|Degraded)"/g,
};

export function counts(source: string) {
	const entries: Record<string, number> = {};
	for (const [name, pattern] of Object.entries(rules)) {
		const n = source.match(pattern)?.length;
		if (n) entries[name] = n;
	}
	return entries;
}

export type Inventory = Record<string, Record<string, number>>;

export function inventory() {
	const result: Inventory = {};
	for (const glob of ["src/**/*.svelte", "rust/gpui/src/**/*.rs", "src/**/*.css"]) {
		for (const path of [...new Bun.Glob(glob).scanSync(".")].sort()) {
			if (path.startsWith("src/components/ui/svelte/") || path.endsWith("/tests.rs") ||
				["src/App.css", "src/components/design/tokens.css", "rust/gpui/src/theme.rs"].includes(path)) continue;
			const found = counts(readFileSync(path, "utf8"));
			if (path.endsWith(".rs")) {
				// Rust comments often document corresponding web classes and elements.
				delete found.control;
				delete found.size;
			}
			if (Object.keys(found).length) result[path] = found;
		}
	}
	return result;
}

export function violations(actual: Inventory, allowed: Inventory) {
	const errors: string[] = [];
	for (const [path, checks] of Object.entries(actual)) {
		for (const [name, count] of Object.entries(checks)) {
			const limit = allowed[path]?.[name] ?? 0;
			if (count > limit) errors.push(`${path}: ${name} (${count} > ${limit})`);
		}
	}
	return errors;
}

export function unregistered(files: string[], nativeSource: string, registry: { web: string; native: string; helper: string }[]) {
	const missing = files.filter((file) => !registry.some((entry) => entry.web === file));
	for (const [, helper] of nativeSource.matchAll(/^pub fn (\w+)\(/gm)) {
		if (!registry.some((entry) => entry.native === "rust/gpui/src/design.rs" && entry.helper === helper)) {
			missing.push("design::" + helper);
		}
	}
	return missing;
}
