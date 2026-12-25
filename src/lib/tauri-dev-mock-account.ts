//! Controlled accounts for the development browser. The desktop fixture reads the same JSON.
import mocks from "./account-mocks.json";
import type { AccessRefusal, KubecoveUser, KubecoveUsers, KubecoveUserUpdate, MyAccount } from "./account-types";

export type AccountMockScript = "local" | "shared" | "member" | "usersUnavailable" | "admin";
interface AccountMock {
	account: MyAccount;
	users: KubecoveUsers | null;
	/** Fails the users read until another script is served. */
	usersError?: string;
}

// SAFETY: the JSON import widens literal unions. The desktop fixture parses the same file into the Rust models.
const scripts = mocks.scripts as Record<AccountMockScript, AccountMock>;
// SAFETY: the desktop fixture parses the same JSON into the Rust `AccessRefusal`.
const refusal = mocks.refusal as AccessRefusal;
export { refusal as accessRefusalMock };
let current: AccountMock = structuredClone(scripts.local);

export function configureAccountMock(script: AccountMockScript): void {
	current = structuredClone(scripts[script]);
}

export function myAccountMock(): MyAccount {
	return structuredClone(current.account);
}

export function listUsersMock(): KubecoveUsers {
	if (current.usersError) throw new Error(current.usersError);
	if (!current.users) throw Object.assign(new Error("users.kubecove.io is forbidden"), { kind: "forbidden" });
	return structuredClone(current.users);
}

export function updateUserMock(update: KubecoveUserUpdate | undefined): KubecoveUser {
	const user = current.users?.users.find((candidate) => candidate.name === update?.name);
	if (!user || !update || update.confirmation !== user.name) throw new Error("confirm this change to the user first");
	if (update.resourceVersion !== user.resourceVersion) {
		throw new Error("This user changed since you opened it. Refresh and review the change again.");
	}
	const { change } = update;
	if (change.kind === "create") user.exists = true;
	if (change.kind === "setGroups") user.groups = change.groups;
	if (change.kind === "block" || change.kind === "unblock") {
		user.blocked = change.kind === "block";
		user.state = user.blocked ? "blocked" : "active";
	}
	if (change.kind === "signOutEverywhere") user.signInsNotBefore = "2026-12-24T09:00:00Z";
	user.resourceVersion = String(Number(user.resourceVersion ?? 0) + 1);
	return structuredClone(user);
}
