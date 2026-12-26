import type { ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderKind, ExternalProviderSaveRequest, ExternalProviderState } from "@/lib/external-metrics-types";

export const PROVIDER_STATES = {
	reachable: "Reachable",
	denied: "Access denied",
	unreachable: "Unreachable",
	incompatible: "Incompatible",
} satisfies Record<ExternalProviderState, string>;
export const PROVIDER_KINDS = { prometheus: "Prometheus", openCost: "OpenCost" } satisfies Record<ExternalProviderKind, string>;

export interface ProviderForm {
	name: string;
	kind: ExternalProviderKind;
	connection: ExternalProviderEndpoint["type"];
	namespace: string;
	service: string;
	port: string;
	scheme: "http" | "https";
	pathPrefix: string;
	url: string;
	auth: ExternalProviderAuth;
	username: string;
	secret: string;
	labels: string;
}

export const emptyProviderForm = (): ProviderForm => ({
	name: "", kind: "prometheus", connection: "serviceProxy", namespace: "", service: "", port: "", scheme: "http",
	pathPrefix: "", url: "", auth: "none", username: "", secret: "", labels: "",
});

export function endpointText(endpoint: ExternalProviderEndpoint): string {
	if (endpoint.type === "url") return endpoint.baseUrl;
	const { namespace, service, port, scheme, pathPrefix } = endpoint;
	return `Service ${namespace}/${service}:${port} over ${scheme}${pathPrefix ? ` at ${pathPrefix}` : ""}`;
}

type Parsed<T> = { value: T; error?: never } | { value?: never; error: string };

function parseEndpoint(form: ProviderForm): Parsed<ExternalProviderEndpoint> {
	if (form.connection === "url") {
		const baseUrl = form.url.trim();
		const url = URL.canParse(baseUrl) ? new URL(baseUrl) : null;
		if (!url || !["http:", "https:"].includes(url.protocol)) return { error: "Enter an http or https URL." };
		// It would be stored and shown as part of the address.
		if (url.username || url.password) return { error: "Remove the credential from the URL and choose a sign-in." };
		return { value: { type: "url", baseUrl } };
	}
	const [namespace, service, pathPrefix] = [form.namespace.trim(), form.service.trim(), form.pathPrefix.trim()];
	const port = /^\d{1,5}$/.test(form.port.trim()) ? Number(form.port) : 0;
	if (!namespace || !service) return { error: "Enter the namespace and the name of the Service." };
	if (port < 1 || port > 65_535) return { error: "Enter a port from 1 to 65535." };
	return { value: { type: "serviceProxy", namespace, service, port, scheme: form.scheme, ...(pathPrefix && { pathPrefix }) } };
}

/** `cluster=dev, region=eu` */
function parseLabels(text: string): Parsed<Record<string, string>> {
	const labels = new Map<string, string>();
	for (const part of text.split(",").map((item) => item.trim()).filter(Boolean)) {
		const [, name, value] = /^([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*(.+)$/.exec(part) ?? [];
		if (!name || !value) return { error: "Enter cluster labels as name=value, separated by commas." };
		labels.set(name, value);
	}
	return { value: Object.fromEntries(labels) };
}

/** What the form would save, without the secret, or what is still missing. */
export function parseProviderForm(form: ProviderForm): Parsed<Omit<ExternalProviderSaveRequest, "clusterContext" | "kubeconfigEnvVar" | "secret">> {
	const name = form.name.trim();
	if (!name) return { error: "Enter a name." };
	const endpoint = parseEndpoint(form);
	if (!endpoint.value) return { error: endpoint.error };
	const labels = parseLabels(form.labels);
	if (!labels.value) return { error: labels.error };
	// The API server reads the Authorization header, so a proxied provider has no credential.
	const auth = endpoint.value.type === "url" ? form.auth : "none";
	if (auth === "basic" && !form.username.trim()) return { error: "Enter the username." };
	if (auth !== "none" && !form.secret) return { error: auth === "basic" ? "Enter the password." : "Enter the token." };
	return { value: { name, kind: form.kind, endpoint: endpoint.value, auth, clusterLabels: labels.value, ...(auth === "basic" && { username: form.username.trim() }) } };
}

/** The address as far as it is complete, to show before saving. */
export function draftEndpointText(form: ProviderForm): string | null {
	const { value } = parseEndpoint(form);
	return value ? endpointText(value) : null;
}
