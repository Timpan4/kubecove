import type { KubecoveUser, KubecoveUserUpdate, KubecoveUsers, MyAccount } from "./account-types";
import type { MyWorkspaceSaved, MyWorkspaces, MyWorkspaceUpdate } from "./my-workspace-types";
import type { TauriClient } from "./tauri";
import { kubeconfigArg } from "./tauri-args";

/** Who is signed in, and what Kubernetes sees (ADR 0056). */
export async function getMyAccount(client: TauriClient, clusterContext?: string, kubeconfigEnvVar?: string): Promise<MyAccount> {
	return client.invoke<MyAccount>("get_my_account", { clusterContext, ...kubeconfigArg(kubeconfigEnvVar) });
}

export async function listKubecoveUsers(client: TauriClient): Promise<KubecoveUsers> {
	return client.invoke<KubecoveUsers>("list_kubecove_users");
}

/** Sends a confirmed change to Kubernetes as the signed-in administrator. */
export async function updateKubecoveUser(client: TauriClient, update: KubecoveUserUpdate): Promise<KubecoveUser> {
	return client.invoke<KubecoveUser>("update_kubecove_user", { update });
}

/** The signed-in person's saved workspaces, when the server keeps them (ADR 0056). */
export async function listMyWorkspaces(client: TauriClient): Promise<MyWorkspaces> {
	return client.invoke<MyWorkspaces>("list_my_workspaces");
}

/** Saves one change. The server merges it with what other clients saved since `update.base`. */
export async function saveMyWorkspace(client: TauriClient, update: MyWorkspaceUpdate): Promise<MyWorkspaceSaved> {
	return client.invoke<MyWorkspaceSaved>("save_my_workspace", { update });
}

export async function deleteMyWorkspace(client: TauriClient, id: string): Promise<void> {
	return client.invoke("delete_my_workspace", { id });
}
