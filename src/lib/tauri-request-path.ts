import type { RequestPath } from "./request-path-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest, ResourceSummary } from "./types";

/** Follows a Service or Ingress to its Pods. A UID refuses an object that replaced the opened one. */
export async function getRequestPath(
	client: TauriClient,
	resource: Pick<ResourceSummary, "cluster" | "kind" | "name" | "namespace" | "uid">,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<RequestPath> {
	return client.invoke<RequestPath>("get_request_path", {
		clusterContext: resource.cluster,
		kind: resource.kind,
		name: resource.name,
		namespace: resource.namespace ?? "",
		uid: resource.uid,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
