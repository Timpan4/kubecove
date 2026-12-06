export function isRecord(value: unknown): value is Record<string, unknown> {
	return value !== null && !Array.isArray(value) && Object(value) === value;
}

export function isString(value: unknown): value is string {
	return String(value) === value;
}

export function isNumber(value: unknown): value is number {
	return Number(value) === value;
}

export function isBoolean(value: unknown): value is boolean {
	return Boolean(value) === value;
}
