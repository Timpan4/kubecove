import { parseAllDocuments, stringify } from "yaml";
import { fluxNamespace } from "./flux";
import type { JsonObject, JsonValue } from "../../src/lib/types";
import { type LabObject, markOwned } from "./lab-owner";

/** Flux accepts only http, https and ssh, so the lab's Git daemon needs a second, read-only way in. */
export const gitHttpUrl = "http://git-server.e2e-system.svc.cluster.local/cgi-bin/git/fixtures.git";
export const httpdPackageName = "git-httpd-package";

export const httpdPins = {
	amd64: { version: "1.37.0-r35", url: "https://dl-cdn.alpinelinux.org/alpine/v3.24/main/x86_64/busybox-extras-1.37.0-r35.apk", sha256: "3f2c6ed379e58ea4399b8de0551bc316eb0f29c89b3c6012d65b30e2cbd81638" },
	arm64: { version: "1.37.0-r35", url: "https://dl-cdn.alpinelinux.org/alpine/v3.24/main/aarch64/busybox-extras-1.37.0-r35.apk", sha256: "99d6001b9d06c06eff8acdecdc3b9b54c1c278f828423c073f50303ca589b9e8" },
} as const;

export function validateHttpdPins(pins: Record<string, { version: string; url: string; sha256: string }> = httpdPins) {
	for (const pin of Object.values(pins)) if (!/^\d+\.\d+\.\d+-r\d+$/.test(pin.version) || !pin.url.startsWith("https://") || !pin.url.includes(pin.version) || !/^[a-f0-9]{64}$/.test(pin.sha256)) throw new Error("invalid immutable httpd pin");
}

/** Serves fetches only, and asks for a password for `denied.git`. `git-http-backend` refuses pushes unless `http.receivepack` is set. */
export function gitCgi(backend = "/tmp/git-daemon/usr/libexec/git-core/git-http-backend", root = "/srv/git") {
	const denied = "case \"$PATH_INFO\" in /denied.git/*) printf 'Status: 401 Unauthorized\\r\\nWWW-Authenticate: Basic realm=\"lab\"\\r\\n\\r\\n'; exit 0;; esac";
	return `#!/bin/sh\n${denied}\nexport GIT_PROJECT_ROOT=${root} GIT_HTTP_EXPORT_ALL=1\nexec ${backend}\n`;
}

const start = [
	"mkdir -p /tmp/git-daemon /tmp/httpd /tmp/www/cgi-bin",
	"tar -xzf /package/git-daemon.apk -C /tmp/git-daemon",
	"tar -xzf /httpd/busybox-extras.apk -C /tmp/httpd",
	`printf %s '${Buffer.from(gitCgi()).toString("base64")}' | base64 -d > /tmp/www/cgi-bin/git`,
	"chmod 755 /tmp/www/cgi-bin/git",
	"exec /tmp/httpd/bin/busybox-extras httpd -f -p 8080 -h /tmp/www",
].join(" && ");

type PodSpec = { containers: JsonObject[]; volumes: JsonObject[] };
type GitServerSpec = { Service: { ports: JsonValue[] }; Deployment: { template: { spec: PodSpec } }; NetworkPolicy: { ingress: JsonValue[] } };

/** Adds the HTTP container, its Service port and a rule for the namespaces that fetch from it to the lab's Git server. */
export function withGitHttp(source: string, owner: string) {
	// SAFETY: the input is the repository's own git-server fixture.
	const objects = parseAllDocuments(source).map((document) => document.toJS() as LabObject);
	const one = <Kind extends keyof GitServerSpec>(kind: Kind) => {
		const object = objects.find((candidate) => candidate.kind === kind);
		if (!object?.spec) throw new Error(`the Git server fixture has no ${kind}`);
		// SAFETY: the kind selects the Kubernetes spec, and the fixture sets the lists named here.
		return object.spec as GitServerSpec[Kind];
	};
	one("Service").ports.push({ name: "http", port: 80, targetPort: "http" });
	const pod = one("Deployment").template.spec;
	const git = pod.containers.find(({ name }) => name === "git");
	if (!git) throw new Error("the Git server fixture has no git container");
	pod.containers.push({
		name: "http",
		image: git.image,
		command: ["sh", "-ec"],
		args: [start],
		ports: [{ name: "http", containerPort: 8080 }],
		readinessProbe: { httpGet: { path: "/cgi-bin/git/fixtures.git/info/refs?service=git-upload-pack", port: "http" }, periodSeconds: 2, timeoutSeconds: 5 },
		resources: { requests: { cpu: "10m", memory: "32Mi" }, limits: { cpu: "200m", memory: "128Mi" } },
		volumeMounts: [
			{ name: "repository", mountPath: "/srv/git", readOnly: true },
			{ name: "package", mountPath: "/package", readOnly: true },
			{ name: "httpd", mountPath: "/httpd", readOnly: true },
		],
		securityContext: git.securityContext,
	});
	pod.volumes.push({ name: "httpd", configMap: { name: httpdPackageName } });
	one("NetworkPolicy").ingress.push({
		from: [fluxNamespace, "argocd"].map((namespace) => ({ namespaceSelector: { matchLabels: { "kubernetes.io/metadata.name": namespace } } })),
		ports: [{ protocol: "TCP", port: 8080 }],
	});
	return objects.map((object) => stringify(markOwned(object, owner))).join("---\n");
}
