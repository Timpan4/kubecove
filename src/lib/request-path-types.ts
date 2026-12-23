/** The configured path of a request from an Ingress or Service to Pods. It never describes observed traffic. */
export interface RequestPath {
	clusterContext: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string | null;
	readAt: string;
	/** Host and path backends of an Ingress. Empty for a Service. */
	routes: RequestRoute[];
	omittedRoutes: number;
	services: ServicePath[];
	omittedServices: number;
}

export interface RequestRoute {
	label: string;
	backend: string;
	/** The Service this route names, or null when its backend is not a Service. */
	service: string | null;
	finding: PathFinding | null;
	/** The outcome when nothing was found. It names the backend and claims no traffic. */
	clear: string | null;
}

export interface ServicePath {
	service: PathObject;
	serviceType: string;
	/** Wording for headless, selectorless and ExternalName Services. */
	note: string | null;
	summary: string;
	/** The first break in path order, then warnings and unverified parts. */
	findings: PathFinding[];
	steps: PathStep[];
}

export interface PathStep {
	label: string;
	value: string;
	objects: PathObject[];
	omitted: number;
}

export interface PathObject {
	apiVersion: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string | null;
	detail: string | null;
}

export interface PathFinding {
	code:
		| "backendUnsupported"
		| "backendServiceMissing"
		| "backendPortMissing"
		| "selectorMatchesNoPod"
		| "noReadyPod"
		| "namedPortMissing"
		| "portNotDeclared"
		| "endpointsMissing"
		| "endpointsOutdated"
		| "readIncomplete";
	severity: "break" | "warning" | "unverified";
	message: string;
	/** The object to open next. */
	next: PathObject | null;
}
