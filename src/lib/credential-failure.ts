import type { JsonObject } from "./types";

/** A failed local credential plugin (ADR 0038). Rust redacts `pluginMessage`. */
export interface CredentialFailure {
	context: string;
	user?: string;
	command: string;
	kubeconfig: string[];
	/** Absent when the kubeconfig files cannot be named exactly in a shell. */
	reproduce?: string;
	exitStatus?: number;
	pluginMessage?: string;
}

// ADR 0038: Rust sends this only for the desktop user's own kubeconfig, with
// the plugin line already redacted. Any other shape is ignored.

function isRecord<Value>(value: Value): value is Value & JsonObject {
	return value !== null && Object(value) === value;
}

function text<Value>(value: Value): value is Value & string {
	// Objects first: converting one with a broken `toString` throws.
	return Object(value) !== value && String(value) === value;
}

function integer<Value>(value: Value): value is Value & number {
	return Number.isInteger(value);
}

export function credentialFailureFrom(cause: unknown): CredentialFailure | undefined {
	if (!isRecord(cause) || cause.kind !== "credentialUnavailable") return undefined;
	const value = cause.credential;
	if (!isRecord(value)) return undefined;
	const { context, command, reproduce, kubeconfig, user, exitStatus, pluginMessage } = value;
	if (!text(context) || !text(command)) return undefined;
	if (!Array.isArray(kubeconfig) || !kubeconfig.every(text)) return undefined;
	return {
		context,
		command,
		kubeconfig,
		reproduce: text(reproduce) ? reproduce : undefined,
		user: text(user) ? user : undefined,
		exitStatus: integer(exitStatus) ? exitStatus : undefined,
		pluginMessage: text(pluginMessage) ? pluginMessage : undefined,
	};
}

const CREDENTIAL_NEXT_STEP =
	"Run the sign-in command in a terminal to see its full output, fix the sign-in, then retry.";

// Without a copyable command, a partial one would read a different kubeconfig.
const CREDENTIAL_NEXT_STEP_WITHOUT_COMMAND =
	"Check this context's user entry in the kubeconfig files below, fix the sign-in, then retry.";

export function credentialNextStep(failure: CredentialFailure): string {
	return failure.reproduce ? CREDENTIAL_NEXT_STEP : CREDENTIAL_NEXT_STEP_WITHOUT_COMMAND;
}

export function credentialTitle(failure: CredentialFailure): string {
	return `Could not sign in to ${failure.context}`;
}

export function credentialSummary(failure: CredentialFailure): string {
	return failure.exitStatus === undefined
		? `The sign-in command ${failure.command} failed.`
		: `The sign-in command ${failure.command} exited with status ${failure.exitStatus}.`;
}

/** The label and value rows the panel lists, in display order. */
export function credentialDetails(failure: CredentialFailure): Array<[string, string]> {
	const rows: Array<[string, string]> = [["Context", failure.context]];
	if (failure.user !== undefined) rows.push(["User", failure.user]);
	rows.push(["Command", failure.command]);
	for (const path of failure.kubeconfig) rows.push(["Kubeconfig", path]);
	return rows;
}
