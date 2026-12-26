import type { GitOpsAdminChange, GitOpsCauseKind, GitOpsSharedFailures } from "../../src/lib/gitops-admin-types";
import { getArgoAdminInventory, getFluxAdminInventory, getGitOpsSharedFailures, previewGitOpsAdministration } from "../../src/lib/tauri-gitops-admin";
import { eventually, type Lab } from "./recovery-session";

/** Every call of the `gitops_admin` area that the lab specs make. None of them writes: a review needs its own start. */
export function adminCalls(lab: Lab, namespaces: string[]) {
	const failures = (context = lab.admin) => getGitOpsSharedFailures(lab.client, context, namespaces);
	return {
		failures,
		/** Polls until the report has what the spec waits for. */
		failuresWith: <T>(what: string, find: (report: GitOpsSharedFailures) => T | undefined, { context = lab.admin, timeoutMs = 120_000 } = {}) =>
			eventually(what, async () => find(await failures(context)), timeoutMs, 2_000),
		argo: (context = lab.admin) => getArgoAdminInventory(lab.client, context, namespaces),
		review: (change: GitOpsAdminChange) => previewGitOpsAdministration(lab.client, { clusterContext: lab.admin, namespace: "argocd", change }),
		flux: (context = lab.admin) => getFluxAdminInventory(lab.client, context, namespaces),
	};
}

export const groupFor = (report: GitOpsSharedFailures, kind: GitOpsCauseKind, label: string) => report.groups.find(({ cause }) => cause.kind === kind && cause.label.includes(label));
export const affectedNames = (group: ReturnType<typeof groupFor>) => (group?.affected ?? []).map(({ object }) => object.name).sort();

export type ArgoRepository = { repo: string; name?: string; githubAppID?: string | number; connectionState?: { status?: string; message?: string } };

/** What Argo CD itself says about its repositories, read from its own API and not through KubeCove. */
export async function argoRepositories(lab: Lab) {
	const origin = `http://127.0.0.1:${await lab.forward({ service: "argocd-server", port: 80 }, "argocd")}`;
	const password = Buffer.from(await lab.kubectl(["get", "secret", "argocd-initial-admin-secret", "-n", "argocd", "-o", "jsonpath={.data.password}"]), "base64").toString("utf8");
	const answer = async <T>(what: string, response: Response): Promise<T> => {
		if (!response.ok) throw new Error(`Argo CD refused ${what} (${response.status})`);
		return response.json();
	};
	const { token } = await answer<{ token: string }>("the sign-in", await fetch(`${origin}/api/v1/session`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ username: "admin", password }) }));
	return async (name: string) => {
		const { items } = await answer<{ items?: ArgoRepository[] | null }>("the list", await fetch(`${origin}/api/v1/repositories?forceRefresh=true`, { headers: { Authorization: `Bearer ${token}` } }));
		return items?.find((repository) => repository.name === name);
	};
}
