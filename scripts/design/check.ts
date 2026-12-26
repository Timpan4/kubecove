import "./tokens";
import { parse } from "svelte/compiler";
import { readFileSync } from "node:fs";
import { VIEWS } from "../../e2e/parity/visual/views";
import { scripts } from "../../package.json";
import baseline from "./baseline.json";
import registry from "./registry.json";
import { inventory, unregistered, violations } from "./rules";

const read = (file: string) => readFileSync(file, "utf8");
const errors = violations(inventory(), baseline);
const roles = new Set<string>();
const captures = new Set(scripts["design:gallery"].split(" ").at(-1)?.split(","));
const shared = [...new Bun.Glob("src/components/design/**/*.svelte").scanSync(".")];
for (const name of unregistered(shared, read("rust/gpui/src/design.rs"), registry)) {
	errors.push(name + ": shared component missing from registry");
}
for (const { role, web, webUse, component, native, nativeUse, helper, view } of registry) {
	if (roles.has(role)) errors.push("Duplicate role " + role);
	roles.add(role);
	const markup = parse(read(web), { modern: true }).fragment;
	const consumer = read(nativeUse).replace("fn " + helper + "(", "");
	const caller = read(webUse);
	const used = component === "OwnershipResourceNode"
		? caller.includes("ownershipResource: OwnershipResourceNode")
		: new RegExp("<" + component + "(?:\\s|/|>)").test(caller);
	if (!markup.nodes.length || !used ||
		!read(native).includes("fn " + helper + "(") || !consumer.includes(helper + "(")) {
		errors.push(role + ": missing implementation or consumer");
	}
	if (!captures.has(view) || !VIEWS.some((v) => v === view) || !read("docs/handbook/design-system.md").includes(role)) {
		errors.push(role + ": missing visual view or documentation");
	}
	if (view === "design-system" && (!read("e2e/parity/visual/Gallery.svelte").includes("<" + component) ||
		!read("rust/gpui/tests/visual/gallery.rs").includes("design::" + helper + "("))) {
		errors.push(role + ": missing paired gallery example");
	}
}
if (errors.length) {
	console.error(errors.join("\n"));
	throw new Error("Reuse a registered component or semantic token. See docs/handbook/design-system.md.");
}
console.log("Checked paired UI roles:", roles.size);
