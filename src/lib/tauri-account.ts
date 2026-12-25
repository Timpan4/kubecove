import type { KubecoveUser, KubecoveUserUpdate, KubecoveUsers, MyAccount } from "./account-types";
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
