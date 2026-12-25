/** Reads the answers of the KubeCove server's session requests. Holds no session state. */
import type { AccessRefusal } from "./account-types";
import { messageFromError } from "./error-redaction";
import type { JsonObject, JsonValue } from "./types";

export function apiUrl(path: string): string {
	return new URL(path, window.location.origin).toString();
}

export function parseSessionErrorMessage(cause: unknown, fallback: string): string {
	const message = messageFromError(cause);
	return message && message !== "Unknown error" ? message : fallback;
}

export class BrowserSessionHttpError extends Error {
	constructor(message: string, readonly status: number) {
		super(message);
	}
}

export function isJsonObject(value: JsonValue | undefined): value is JsonObject {
	return value !== null && value !== undefined && Object(value) === value && !Array.isArray(value);
}

export function isString<Value>(value: Value): value is Value & string {
	// oxlint-disable-next-line anti-slop/no-runtime-typeof -- Validate server and WebSocket input without coercion.
	return typeof value === "string";
}

/** The access refusal a session request returned, or null for any other error. */
export function accessRefusalFrom(result: JsonValue): AccessRefusal | null {
	if (!isJsonObject(result) || !isJsonObject(result.access)) return null;
	const { reason, title, message, nextSteps, user } = result.access;
	if (!isString(reason) || !isString(title) || !isString(message) || !Array.isArray(nextSteps) || !isJsonObject(user)) return null;
	if (!isString(user.userName) || !isString(user.issuer) || !isString(user.subject) || !Array.isArray(user.ignoredGroups)) return null;
	const access: JsonValue = result.access;
	// SAFETY: the fields the refusal screen reads were checked above. The server serializes `AccessRefusal`.
	return access as JsonValue & AccessRefusal;
}
