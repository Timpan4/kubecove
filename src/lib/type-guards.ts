/* oxlint-disable anti-slop/no-unknown-parameters, anti-slop/no-runtime-typeof -- These guards inspect unparsed values without coercion so callers can validate them. */

// oxlint-disable-next-line anti-slop/no-unsafe-dictionary-type -- Each property still needs validation after the object check.
export function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isString(value: unknown): value is string {
	return typeof value === "string";
}

export function isNumber(value: unknown): value is number {
	return typeof value === "number" && !Number.isNaN(value);
}

export function isBoolean(value: unknown): value is boolean {
	return typeof value === "boolean";
}
