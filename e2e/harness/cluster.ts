/** Extra worker Nodes make a scheduler choice possible. The default lab has one Node for everything. */
export function kindConfig(workers = 0) {
	return `kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnetworking:\n  disableDefaultCNI: true\nnodes:\n  - role: control-plane\n${"  - role: worker\n".repeat(workers)}`;
}

export function kindDeleteArgs(cluster: string, kubeconfig: string) {
	if (!cluster || !kubeconfig) throw new Error("exact cluster cleanup requires cluster and kubeconfig");
	return ["delete", "cluster", "--name", cluster, "--kubeconfig", kubeconfig];
}
