//! Controlled accounts for the development browser. The desktop fixture reads the same JSON.
import mocks from "./account-mocks.json";
import type { AccessRefusal, KubecoveUser, KubecoveUsers, KubecoveUserUpdate, MyAccount } from "./account-types";
import type { MyWorkspace, MyWorkspaceSaved, MyWorkspaces, MyWorkspaceUpdate } from "./my-workspace-types";
import type { MockHandler } from "./tauri-dev-mock-contract";

export type AccountMockScript = "local" | "shared" | "member" | "keepsWorkspaces" | "usersUnavailable" | "admin";
interface AccountMock {
	account: MyAccount;
	users: KubecoveUsers | null;
	/** Fails the users read until another script is served. */
	usersError?: string;
	/** The workspaces the server keeps for this person. Absent where it keeps none. */
	workspaces?: MyWorkspace[];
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

function myAccountMock(): MyAccount {
	return structuredClone(current.account);
}

function listUsersMock(): KubecoveUsers {
	if (current.usersError) throw new Error(current.usersError);
	if (!current.users) throw Object.assign(new Error("users.kubecove.io is forbidden"), { kind: "forbidden" });
	return structuredClone(current.users);
}

function updateUserMock(update: KubecoveUserUpdate | undefined): KubecoveUser {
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

function listWorkspacesMock(): MyWorkspaces {
	return { available: current.workspaces !== undefined, workspaces: structuredClone(current.workspaces ?? []) };
}

/** Keeps the fields a client did not send. Conflicts are the server's, and have unit tests there. */
function saveWorkspaceMock(update: MyWorkspaceUpdate): MyWorkspaceSaved {
	const kept = current.workspaces ?? [];
	current.workspaces = kept;
	const stored = kept.find(({ id }) => id === update.id);
	if (!stored && update.base) return { outcome: "deleted" };
	const document = { ...stored?.document, ...structuredClone(update.document) };
	if (stored) stored.document = document;
	else kept.push({ id: update.id, document });
	return { outcome: "saved", document: structuredClone(document) };
}

export const accountMockHandlers = {
	get_my_account: myAccountMock,
	list_kubecove_users: listUsersMock,
	update_kubecove_user: ({ update }) => updateUserMock(update && "change" in update ? update : undefined),
	list_my_workspaces: listWorkspacesMock,
	save_my_workspace: ({ update }) => {
		if (!update || !("document" in update)) throw new Error("A workspace change is required");
		return saveWorkspaceMock(update);
	},
	delete_my_workspace: ({ id }) => {
		current.workspaces = current.workspaces?.filter((workspace) => workspace.id !== id);
		return null;
	},
} satisfies Record<string, MockHandler>;
