import { fixturePaths } from "./platform";

/** One worker to drain and one that can take its Pods. */
export const nodesWorkers = 2;

export const nodesSpecs = ["plan-manifests", "plan-bulk", "node-drain", "debug-container", "container-files"].map((name) => `./specs/real/${name}.e2e.ts`);

/** Reads `KUBECOVE_E2E_LAB`. Teardown reads the ownership record instead, so it works with any value. */
export function labProfile(value: string | undefined, action: string, recovery: boolean): "platform" | "nodes" {
	if (action !== "run" || !value || value === "platform") return "platform";
	if (value !== "nodes") throw new Error("KUBECOVE_E2E_LAB must be platform or nodes");
	if (recovery) throw new Error("--recovery-lab needs the platform lab, not KUBECOVE_E2E_LAB=nodes");
	return "nodes";
}

const controlPlaneOnly = JSON.stringify({ spec: { template: { spec: { nodeSelector: { "node-role.kubernetes.io/control-plane": "" } } } } });

/**
 * A cluster with real scheduling choices and nothing else: no Argo CD, Helm releases, metrics or storage.
 * CoreDNS, the Cilium operator and Kind's volume provisioner stay on the control plane, so a drain moves only the Pods of the spec.
 */
export async function applyNodesLab(kubectl: (args: string[]) => Promise<{ stdout: string }>, applyCilium: (values: string) => Promise<void>) {
	await applyCilium(fixturePaths.ciliumNodesValues);
	await kubectl(["patch", "deployment", "coredns", "-n", "kube-system", "--type=merge", "-p", controlPlaneOnly]);
	await kubectl(["patch", "deployment", "local-path-provisioner", "-n", "local-path-storage", "--type=merge", "-p", controlPlaneOnly]);
	await kubectl(["rollout", "status", "daemonset/cilium", "-n", "kube-system", "--timeout=300s"]);
	await kubectl(["rollout", "status", "deployment/cilium-operator", "-n", "kube-system", "--timeout=240s"]);
	await kubectl(["wait", "--for=condition=Ready", "node", "--all", "--timeout=240s"]);
	await kubectl(["rollout", "status", "deployment/coredns", "-n", "kube-system", "--timeout=240s"]);
	await kubectl(["rollout", "status", "deployment/local-path-provisioner", "-n", "local-path-storage", "--timeout=240s"]);
}
