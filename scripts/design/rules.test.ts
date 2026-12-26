import { expect, test } from "bun:test";
import { counts, unregistered, violations } from "./rules";

test("flag direct controls, one-off styles and hand-built health badges", () => {
	expect(counts('<button class="text-[13px]"><Badge>Healthy</Badge></button>')).toEqual({ control: 1, size: 1, health: 1 });
	expect(counts('ui::status_badge(Tone::Error, "Degraded").bg(rgb(0xff3030))')).toEqual({ color: 1, health: 1 });
	expect(counts('<Button><StatusIndicator {label} {state} /></Button>')).toEqual({});
	expect(counts("design::indicator(state, label)")).toEqual({});
});

test("use the paired status label for plain verdicts and preserve accessible overrides", () => {
	const props = "variant={toneBadgeVariant(state.tone)} class={compactToneBadgeClass(state.tone)}";
	expect(counts(`<Badge ${props}>{state.label}</Badge>`)).toEqual({ duplicateStatus: 1 });
	expect(counts(`<Badge ${props} aria-label={description}>{state.label}</Badge>`)).toEqual({});
});

test("old allowances cannot be spent in another file or category", () => {
	const old = { a: { control: 2 } };
	expect(violations({ a: { control: 1 } }, old)).toEqual([]);
	expect(violations({ a: { control: 3, size: 1 }, b: { control: 1 } }, old)).toHaveLength(3);
});

test("each new shared role must be registered in both clients", () => {
	const registry = [{ web: "Status.svelte", native: "rust/gpui/src/design.rs", helper: "indicator" }];
	expect(unregistered(["Status.svelte", "OneOff.svelte"], "pub fn indicator() {}\npub fn extra() {}", registry))
		.toEqual(["OneOff.svelte", "design::extra"]);
});
