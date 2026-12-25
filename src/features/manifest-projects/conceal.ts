import type { ManifestFieldChange, ManifestFileRole } from "@/lib/manifest-projects-types";

// Which text of a local file may show without being asked for. The files are the user's own, but a
// screen is often shared. The rules are those of `rust/gpui/src/manifest_projects/conceal.rs`.

const HIDDEN = "(hidden)";
/** The list and the rule of `is_sensitive_name` in the Rust models. `manifest-sensitive-names.json` has the cases of both clients. */
export const SENSITIVE_WORDS = ["password", "passwd", "passphrase", "secret", "token", "key", "credential", "cert", "auth", "dsn", "connection"];

/** `null` text cannot be checked line by line, so none of it may show. */
export interface ConcealedText {
	text: string | null;
	/** Values were replaced by `(hidden)`. */
	hidden: boolean;
}

function isSensitive(key: string): boolean {
	// The other characters stay, so a word never spans two keys of a path.
	const name = key.replace(/[-_\s]/g, "").toLowerCase();
	return SENSITIVE_WORDS.some((part) => name.includes(part));
}

/** The role by name, for a file that no preview has classified. */
function guessRole(name: string): ManifestFileRole | undefined {
	if (name.startsWith("values")) return "helmValues";
	return ["kustomization.yaml", "kustomization.yml", "Kustomization"].includes(name) ? "kustomization" : undefined;
}

/** Finds `kind: Secret` however it is quoted or laid out. Kinds that start with `Secret` count too. */
function declaresSecret(content: string): boolean {
	return /kind:(?:!!str)?Secret/.test(content.replace(/[\s"']/g, ""));
}

/** A mapping written as `{a: b}`, where one line can hold several keys. An empty one and a template action are none. */
function hasFlowMapping(content: string): boolean {
	return content.replaceAll("{{", "").replaceAll("}}", "").replaceAll("{}", "").includes("{");
}

/** The column, name and rest of a line's mapping key, also below list dashes and in a comment. */
function mappingKey(line: string): { column: number; key: string; rest: string } | null {
	let body = line.trimStart();
	while (body.startsWith("- ") || body.startsWith("#")) body = body.slice(body.startsWith("#") ? 1 : 2).trimStart();
	const column = line.length - body.length;
	const quote = body[0];
	if (quote === '"' || quote === "'") {
		const end = body.indexOf(quote, 1);
		const rest = end < 0 ? "" : body.slice(end + 1).trimStart();
		return rest.startsWith(":") ? { column, key: body.slice(1, end), rest: rest.slice(1) } : null;
	}
	const colon = body.indexOf(":");
	return colon < 0 ? null : { column, key: body.slice(0, colon).trimEnd(), rest: body.slice(colon + 1) };
}

/** The lines with the `value` of a mapping whose `name` is sensitive, as in a list of environment variables. */
function namedValues(lines: readonly string[]): Set<number> {
	const found = new Set<number>();
	type Mapping = { sensitive: boolean; values: number[] };
	// Open mappings by column. A comment does not end the mapping around it, so comments have their own.
	const [text, comments] = [new Map<number, Mapping>(), new Map<number, Mapping>()];
	for (const [index, line] of lines.entries()) {
		const entry = mappingKey(line);
		if (!entry) continue;
		const { column, key, rest } = entry;
		const open = line.trimStart().startsWith("#") ? comments : text;
		for (const other of open.keys()) if (other > column) open.delete(other);
		// A dash starts the next item of the list.
		const known = line.slice(0, column).includes("-") ? undefined : open.get(column);
		const mapping = known ?? { sensitive: false, values: [] };
		open.set(column, mapping);
		if (key === "name" && isSensitive(rest)) mapping.sensitive = true;
		if (key === "value") mapping.values.push(index);
		// The name can come after the value.
		if (mapping.sensitive) for (const value of mapping.values.splice(0)) found.add(value);
	}
	return found;
}

/** The text without the values that are likely secret. It keeps every line, because a jump goes to a line number. */
export function conceal(path: string, content: string, knownRole?: ManifestFileRole): ConcealedText {
	const withheld: ConcealedText = { text: null, hidden: true };
	const name = path.slice(path.lastIndexOf("/") + 1);
	const role = knownRole ?? guessRole(name);
	const yaml = /\.(?:yaml|yml|tpl)$/.test(name) || name === "Kustomization";
	if (!yaml && !name.endsWith(".json")) return withheld;
	const secret = declaresSecret(content);
	const values = role === "helmValues";
	if ((secret || values) && (!yaml || hasFlowMapping(content))) return withheld;
	const hides = (key: string) =>
		(secret && (key === "data" || key === "stringData" || key.endsWith("last-applied-configuration")))
		|| (role === "kustomization" && (key === "literals" || (secret && key === "value")))
		|| (values && isSensitive(key));
	const source = content.split(/\r?\n/);
	const named = values ? namedValues(source) : new Set<number>();
	let hidden = false;
	/** The indent of the hidden key whose nested lines are hidden too. */
	let below: number | null = null;
	const lines = source.map((line, index) => {
		const body = line.trimStart();
		const indent = line.length - body.length;
		if (below !== null) {
			if (body === "") return "";
			if (indent > below || (indent === below && body.startsWith("- "))) return `${" ".repeat(indent)}${HIDDEN}`;
			below = null;
		}
		const found = mappingKey(line);
		if (!found || !(hides(found.key) || named.has(index))) return line;
		hidden = true;
		below = found.column;
		const head = line.slice(0, line.length - found.rest.length).trimEnd();
		return found.rest.trim() === "" ? head : `${head} ${HIDDEN}`;
	});
	return { text: lines.join("\n"), hidden };
}

/** A values comparison reads the same local files, so a value that the source hides stays hidden there too. */
export function concealValue(field: ManifestFieldChange): ManifestFieldChange {
	return field.redacted || !isSensitive(field.path) ? field : { path: field.path, redacted: true };
}
