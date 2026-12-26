/** Multi-architecture index digests that the registries report for these tags. */
export const providerImages = {
	prometheus: "docker.io/prom/prometheus:v3.17.0@sha256:a6f2ddb4d32d78318cb4b13444db5bc15121785be19b74599ae1067a9a20761c",
	bun: "docker.io/oven/bun:1.4.4-alpine@sha256:4cf82f5686b196504fe119db3fcd9185b191f82ece82c40680e597228ec6070a",
	busybox: "docker.io/library/busybox:1.38.0@sha256:fd7dc98638c8e305f4dc34e979f1c0fdfdcaeb0fbf8fcff77ae834b6da3d7e6e",
	opencost: "ghcr.io/opencost/opencost:1.122.0@sha256:8e8f5ef74550f15878689de8ed57bafa3205e1a11e2f8c8b71f8f14b17ee65a1",
} as const;

export function validateProviderPins(images: Record<string, string> = providerImages) {
	for (const [name, image] of Object.entries(images)) if (!/^[a-z0-9.]+\/[a-z0-9/-]+:v?\d+\.\d+\.\d+(?:-alpine)?@sha256:[a-f0-9]{64}$/.test(image)) throw new Error(`invalid immutable ${name} image`);
}
