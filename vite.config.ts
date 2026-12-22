import { fileURLToPath } from "node:url";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";
import { devInteractionsPlugin } from "./scripts/dev-interactions-plugin.ts";
import { frontendBundleReportPlugin } from "./scripts/frontend-bundle-report.ts";

export default defineConfig(({ command }) => {
	const releaseChannel = process.env.KUBECOVE_PUBLIC_RELEASE_CHANNEL === "stable" ? "stable" : "dev";
	const profiling = process.env.KUBECOVE_PUBLIC_PROFILE === "true";
	const skipBundleReport = process.env.KUBECOVE_SKIP_BUNDLE_REPORT === "1";
	const devMocks = command === "serve" && process.env.KUBECOVE_PUBLIC_RUNTIME !== "web";
	// Settings -> Diagnostics interaction recordings mirror to e2e/artifacts while serving.
	const devInteractionsEndpoint = command === "serve" ? "/__kubecove/dev-interactions" : "";
	return {
		plugins: [
			svelte(), tailwindcss(), frontendBundleReportPlugin(releaseChannel, profiling, skipBundleReport),
			devInteractionsEndpoint ? devInteractionsPlugin(devInteractionsEndpoint) : null,
		],
		resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
		// First opening a deferred screen must not trigger optimizer reloads.
		optimizeDeps: {
			include: [
				"@codemirror/commands",
				"@codemirror/lang-yaml",
				"@codemirror/language",
				"@codemirror/lint",
				"@codemirror/state",
				"@codemirror/view",
				"@lezer/highlight",
				"@tanstack/svelte-virtual",
				"@xterm/addon-fit",
				"@xterm/xterm",
				"diff",
				"yaml",
			],
		},
		define: {
			"process.env.KUBECOVE_PUBLIC_DEV": JSON.stringify(String(command === "serve")),
			"process.env.KUBECOVE_PUBLIC_DEV_MOCKS": JSON.stringify(String(devMocks)),
			"process.env.KUBECOVE_PUBLIC_PROFILE": JSON.stringify(String(profiling)),
			"process.env.KUBECOVE_PUBLIC_RELEASE_CHANNEL": JSON.stringify(releaseChannel),
			"process.env.KUBECOVE_PUBLIC_DEV_INTERACTIONS": JSON.stringify(devInteractionsEndpoint),
		},
		build: {
			// Preserve native dynamic imports and BigInt on older WebKit releases.
			target: "safari15",
			rolldownOptions: {
				output: {
					// A shared chunk's full name lists every entry that uses it, and every importer
					// repeats that name. The hash already keeps names unique.
					chunkFileNames: ({ name }) => `assets/${name.split("~")[0]}-[hash].js`,
					codeSplitting: {
						groups: [
							{ name: "vendor-svelte", test: /node_modules[\\/]svelte[\\/]/, entriesAware: true },
							{ name: "vendor-query", test: /node_modules[\\/]@tanstack[\\/]/, entriesAware: true },
							{ name: "vendor-bits", test: /node_modules[\\/]bits-ui[\\/]/, entriesAware: true },
							{ name: "vendor-icons", test: /node_modules[\\/]lucide-svelte[\\/]/, entriesAware: true },
							{ name: "vendor-yaml", test: /node_modules[\\/]yaml[\\/]/, entriesAware: true },
						],
					},
				},
			},
		},
		server: {
			port: 1430,
			strictPort: true,
			host: "localhost",
			watch: { ignored: ["**/rust/**", "**/.e2e/**", "**/.t/**", "**/e2e/artifacts/**"] },
		},
		preview: { host: "127.0.0.1", port: Number(process.env.PORT ?? 4173), strictPort: true },
	};
});
