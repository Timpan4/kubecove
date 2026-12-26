import { paletteButton, paletteInput } from "../web-locators";
// Captures reference screenshots of the Svelte web frontend with browser mocks.
// Usage: bun e2e/parity/visual/capture-web.ts <output-dir>
import { mkdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { chromium, type Page } from "playwright-core";
import { chromeExecutable, freePort, readinessTimeoutMs, startIdentity, stopGroup, waitFor } from "../../../.agents/skills/verify-kubecove/scripts/processes";
import { action } from "../web";
import { VIEWPORT, VIEWS, type View } from "./views";

async function show(page: Page, view: View) {
	switch (view) {
        case "settings-updates.header-popover":
            await action(page, { action: "configureSettingsMock", script: "update-available" });
            await action(page, { action: "openLauncher" });
            await action(page, { action: "openSavedWorkspace", name: "Parity mock workspace" });
            await action(page, { action: "updateStatusControl", control: "Open" });
            await action(page, { action: "updateStatusControl", control: "Check" });
            await page.getByText("Filter pods by owner.").waitFor();
            return;
        case "workspace-editor":
            await action(page, { action: "openLauncher" });
            await action(page, { action: "editSavedWorkspace", name: "Parity mock workspace" });
            return;
        case "account-workspaces":
            await action(page, { action: "configureAccountMock", script: "keepsWorkspaces" });
            await action(page, { action: "configureSettingsMock", script: "oidc-server" });
            await action(page, { action: "openLauncher" });
            await action(page, { action: "openSettings" });
            await action(page, { action: "showSettingsSection", section: "Remote server" });
            await action(page, { action: "fillSettingsField", field: "Server URL", value: "http://127.0.0.1:43117" });
            await action(page, { action: "clickSettingsButton", label: "Connect" });
            await action(page, { action: "clickSettingsButton", label: "Sign in" });
            await action(page, { action: "expectSettingsText", value: "Connected to" });
            await action(page, { action: "closeSettings" });
            await action(page, { action: "expectSettingsText", value: "Workspaces are saved to your account on this server." });
            return;
        case "launcher-errors":
            await action(page, { action: "configureShellRead", phase: "contexts-failed" });
            await action(page, { action: "openLauncher" });
            await action(page, { action: "expectLauncherRetry", read: "contexts" });
            return;
        case "argo-connection":
            await action(page, { action: "openPage", page: "GitOps" });
            await action(page, { action: "argoConnectionDialog", operation: "open", open: true, checked: false, control: "" });
            await page.getByLabel("Kubernetes service", { exact: true }).waitFor();
            return;
        case "argo-connected": case "argo-review": case "argo-desired":
            await action(page, { action: "openPage", page: "GitOps" });
            await action(page, { action: "openGitOpsDetails", kind: "Application", name: "tenant-ledger", namespace: "argocd" });
            await action(page, { action: "connectArgoProfile", url: "https://argocd.example.test" });
            await action(page, { action: "expectArgoText", text: "Connected Argo CD API" });
            if (view === "argo-review") {
                await action(page, { action: "reviewArgoOperation", operation: "Sync" });
                await action(page, { action: "expectArgoReview", operation: "sync", name: "tenant-ledger", namespace: "argocd", transport: "connected" });
            }
            if (view === "argo-desired") await action(page, { action: "argoDocument", view: "Desired", contains: "kind: StatefulSet" });
            if (view === "argo-connected") {
                await action(page, { action: "argoDocument", view: "Changes", contains: "kubecove.dev/state" });
                await page.getByRole("tabpanel").getByText("kubecove.dev/state", { exact: false }).first().scrollIntoViewIfNeeded();
            }
            return;
        case "settings-account": case "settings-users":
            await action(page, { action: "configureAccountMock", script: view === "settings-users" ? "admin" : "member" });
            await page.getByRole("button", { name: "Open settings", exact: true }).click();
            await page.getByRole("button", { name: "Account", exact: true }).click();
            await page.getByRole("region", { name: "Kubernetes access", exact: true }).waitFor();
            if (view === "settings-users") await page.getByRole("button", { name: "Refresh users", exact: true }).scrollIntoViewIfNeeded();
            return;
        case "settings-appearance": case "settings-sessions": case "settings-yaml": case "settings-diagnostics": case "settings-advanced":
        case "settings-agents": case "settings-remote": case "settings-updates": case "settings-kubeconfig":
            await page.getByRole("button", { name: "Open settings", exact: true }).click();
            await page.getByRole("button", { name: ({ "settings-agents": "AI agents", "settings-appearance": "Appearance", "settings-sessions": "Live sessions", "settings-yaml": "YAML", "settings-diagnostics": "Diagnostics", "settings-advanced": "Advanced", "settings-remote": "Remote server", "settings-updates": "Updates", "settings-kubeconfig": "Kubeconfig" })[view], exact: true }).click();
            return;
        case "forward-start": case "forward-active": case "exec-session": {
            await page.getByRole("button", { name: "Resources", exact: true }).first().click();
            await page.getByRole("textbox", { name: "Search resources" }).fill("payments-api-7d9c9b7f8d-k2r9p");
            await page.getByRole("button", { name: "Open resource payments-api-7d9c9b7f8d-k2r9p", exact: true }).click();
            await page.getByRole("tab", { name: view === "exec-session" ? "Exec" : "Forward", exact: true }).click();
            if (view === "exec-session") {
                await action(page, { action: "execControl", operation: "start", container: "app", command: "/bin/sh" });
                await action(page, { action: "expectExecState", container: "app", status: "running", contains: "Controlled exec app" });
            } else {
                await action(page, { action: "configureForward", remote: "9090", local: "19090" });
                if (view === "forward-active") {
                    await action(page, { action: "forwardControl", operation: "start" });
                    await action(page, { action: "expectForwardState", target: "Pod/payments-api-7d9c9b7f8d-k2r9p:9090", local: "19090", status: "listening", count: 1 });
                }
            }
            return;
        }
		case "usage-footer":
            await page.getByRole("button", { name: "Open settings", exact: true }).click();
            await page.getByRole("switch", { name: "Show CPU and memory footer", exact: true }).click();
            await page.locator("footer").getByText("CPU 3.8% · WSS -- · RSS 370 MB · PSS 287 MB · 3 processes", { exact: true }).waitFor();
            return;
        case "live-limited":
        case "live-failed":
        case "live-reconnecting":
            await page.getByRole("button", { name: "Resources", exact: true }).first().click();
            await page.getByRole("button", { name: "Live updates and refresh options" }).first().getByText("Live", { exact: true }).waitFor();
            await page.evaluate(`import('/src/lib/tauri-dev-mock-live.ts').then(m => m.replayLiveData(${JSON.stringify(view === "live-limited" ? "forbidden" : view === "live-failed" ? "failed" : "reconnecting")}))`);
            await page.getByRole("button", { name: "Live updates and refresh options" }).first().getByText(view === "live-limited" ? "Polling (limited)" : view === "live-failed" ? "Refresh failed" : "Reconnecting", { exact: true }).waitFor();
            if (view === "live-reconnecting") await page.getByText("Showing last observed state. Activity indicators are paused until live updates recover.", { exact: true }).waitFor();
            return;
        case "custom-search":
            await action(page, { action: "searchCustomKinds", value: "kustom" });
            await action(page, { action: "expectCustomGroup", group: "kustomize.toolkit.fluxcd.io", visible: true });
            return;
        case "named-views":
            await action(page, { action: "openResources" });
            await action(page, { action: "openNamedViews", via: "pointer" });
            await page.getByRole("dialog", { name: "Named views" }).waitFor();
            return;
        case "kind-picker":
            await action(page, { action: "openResources" });
            await action(page, { action: "openKindPicker" });
            await action(page, { action: "searchKindPicker", value: "Service" });
            return;
        case "resources-no-scope": {
            await action(page, { action: "openResources" });
            await action(page, { action: "openKindPicker" });
            // Uncheck every selected kind, whatever the default scope holds.
            const checked = page.getByRole("checkbox", { checked: true });
            while (await checked.count() > 0) await checked.first().click();
            await action(page, { action: "closeKindPicker" });
            await page.getByText("No resource scope", { exact: true }).waitFor();
            return;
        }
        case "gateway":
            await action(page, { action: "configureShellRead", phase: "gateway-api" });
            await page.getByRole("button", { name: "Expand Custom Resources", exact: true }).click();
            await page.getByRole("button", { name: "Expand gateway.networking.k8s.io", exact: true }).click();
            await page.getByRole("treeitem").filter({ has: page.getByText("HTTPRoute", { exact: true }) }).last().click();
            await page.getByRole("button", { name: "Open resource checkout", exact: true }).click();
            await page.getByRole("group", { name: "Service payments/payments-ledger:80", exact: true }).evaluate((card) => card.scrollIntoView({ block: "center" }));
            return;
        case "request-path": {
            await page.getByRole("button", { name: "Resources", exact: true }).first().click();
            await page.getByRole("textbox", { name: "Search resources" }).fill("payments-api");
            await page.locator("tr").filter({ has: page.getByText("Ingress", { exact: true }) }).getByRole("button", { name: "Open resource payments-api", exact: true }).click();
            const section = page.getByRole("region", { name: "Configured path", exact: true });
            await section.getByText(/^Read at /).waitFor();
            await section.evaluate((element) => element.scrollIntoView({ block: "start" }));
            return;
        }
        case "custom-resources":
            await page.getByRole("button", { name: "Expand Custom Resources", exact: true }).click();
            await page.getByRole("button", { name: "Expand kustomize.toolkit.fluxcd.io", exact: true }).click();
            await page.getByRole("treeitem").filter({ has: page.getByText("Kustomization", { exact: true }) }).last().click();
            await page.getByRole("button", { name: "Open resource platform", exact: true }).waitFor();
            return;
        case "overview":
			return;
		case "cluster-overview":
			// The row's accessible name also includes its "Expand" button label.
			await page.getByRole("treeitem").filter({ hasText: /^\s*Cluster Overview\s*$/ }).click();
			await page.getByRole("button", { name: /^Open resource / }).first().waitFor();
			return;
		case "namespace-list":
			await page.getByRole("button", { name: "Resources", exact: true }).first().click();
			await page.getByRole("button", { name: "View all", exact: true }).click();
			await page.getByRole("table", { name: "Namespaces", exact: true }).getByRole("button", { name: "payments", exact: true }).waitFor();
			return;
		case "network-flow":
        case "metrics":
        case "resources":
			await page.getByRole("button", { name: "Resources", exact: true }).first().click();
			await page.getByRole("button", { name: /^Open resource / }).first().waitFor();
            if (view === "network-flow") await page.getByRole("button", { name: "Network Flow", exact: true }).click();
            if (view === "metrics") await page.getByRole("textbox", { name: "Search resources" }).fill("payments-api");
			return;
		case "detail":
		case "yaml":
		case "events":
		case "logs":
		case "revisions":
		case "actions-image": case "actions-environment": case "actions-resources": case "actions-labels": case "actions-annotations": case "actions-rollback": case "yaml-edit": case "yaml-kyaml":
		case "actions": {
			await page.getByRole("button", { name: "Resources", exact: true }).first().click();
			await page.getByRole("textbox", { name: "Search resources" }).fill("payments-api");
			const row = page.locator("tr").filter({ has: page.getByRole("button", { name: "Open resource payments-api", exact: true }) }).filter({ has: page.getByText("Deployment", { exact: true }) });
			await row.getByRole("button", { name: "Open resource payments-api", exact: true }).click();
			await page.getByRole("button", { name: "Close resource details" }).waitFor();
			// The pane opens on a loading placeholder; capture the loaded detail.
			await page.getByRole("tab", { name: "Details", exact: true }).waitFor();
			await page.getByText("Loading resource details", { exact: false }).waitFor({ state: "hidden" });
			if (view.startsWith("yaml")) {
				await page.getByRole("tab", { name: "YAML", exact: true }).click();
				await page.getByText("kind: Deployment", { exact: false }).first().waitFor();
			}
			if (view === "events") {
				await page.getByRole("tab", { name: "Events", exact: true }).click();
				await page.getByRole("textbox", { name: "Filter resource events" }).waitFor();
			}
			if (view === "logs") {
				await page.getByRole("tab", { name: "Logs", exact: true }).click();
				await page.getByText("downstream retry budget at 82%", { exact: false }).waitFor();
			}
			if (view === "revisions") {
				await page.getByRole("tab", { name: "Revisions", exact: true }).click();
				await page.getByRole("combobox", { name: "Comparison revision" }).waitFor();
			}
			if (view.startsWith("actions")) {
				await page.getByRole("tab", { name: "Actions", exact: true }).click();
				await page.locator('[data-resource-action="replicas"]').waitFor();
				await page.getByText("Loading", { exact: false }).waitFor({ state: "hidden" });
			}
			if (view.startsWith("actions-")) {
				const editor = view.slice("actions-".length);
				const row = page.locator(`[data-resource-action="${editor}"]`);
				const label = { image: "Image", environment: "Environment", resources: "Requests and limits", labels: "Labels", annotations: "Annotations", rollback: "Revision" }[editor];
				if (!label) throw new Error(`Unknown editor ${editor}`);
				await page.getByRole("textbox", { name: "Resource action filter", exact: true }).fill(label);
				await row.getByRole("button", { name: editor === "rollback" ? "Roll back" : "Edit", exact: true }).click();

			}
			if (view === "yaml-kyaml") {
				await page.getByRole("combobox", { name: "YAML encoding", exact: true }).click();
				await page.getByRole("option", { name: "KYAML", exact: true }).click();
			}
			if (view.startsWith("yaml-edit")) await page.getByRole("button", { name: "Edit YAML", exact: true }).click();
			return;
		}
		case "incidents":
			await page.getByRole("treeitem").filter({ has: page.getByText("Incidents", { exact: true }) }).click();
			await page.getByText("Guided investigation", { exact: true }).waitFor();
			return;
		case "logs.pod": case "logs.pod-paused": {
				// The multi-container Pod from the mocks, whose container picker and long names exercise the toolbar.
				await page.getByRole("button", { name: "Resources", exact: true }).first().click();
				await page.getByRole("textbox", { name: "Search resources" }).fill("argocd-dex-server");
				await page.getByRole("button", { name: "Open resource argocd-dex-server-6d7f9c5b8-q4w2n", exact: true }).click();
				await page.getByRole("button", { name: "Close resource details" }).waitFor();
				await page.getByRole("tab", { name: "Details", exact: true }).waitFor();
				await page.getByText("Loading resource details", { exact: false }).waitFor({ state: "hidden" });
				await page.getByRole("tab", { name: "Logs", exact: true }).click();
				await page.getByText("downstream retry budget at 82%", { exact: false }).waitFor();
				if (view === "logs.pod-paused") {
					await page.getByRole("button", { name: "Pause", exact: true }).click();
					await page.getByRole("button", { name: "Resume", exact: true }).waitFor();
				}
				return;
			}
			case "port-forwards":
			await page.getByRole("treeitem").filter({ has: page.getByText("Port Forwards", { exact: true }) }).click();
			await page.getByText("Active local tunnels with guarded stop controls.", { exact: true }).waitFor();
			return;
		case "rbac":
			await page.getByRole("treeitem", { name: /^(?:Expand RBAC )?RBAC$/ }).click();
			await page.getByText("Verify exact action", { exact: true }).waitFor();
			return;
		case "workspaces":
			await action(page, { action: "openLauncher" });
			return;
		case "settings":
			await page.getByRole("button", { name: "Open settings", exact: true }).click();
			await page.getByRole("heading", { level: 2, name: "General", exact: true }).waitFor();
			return;
		case "palette":
		case "palette-preview":
			await paletteButton(page).click();
			await paletteInput(page).fill("payments");
			await page.getByRole("option").first().waitFor();
			if (view === "palette-preview") {
				await page.getByRole("button", { name: "Preview", exact: true }).click();
				await page.getByRole("region", { name: "Selection preview" }).waitFor();
			}
			return;
		case "gitops":
		case "gitops-list":
		case "flux":
		case "argo-app":
		case "yaml-edit-kyaml":
		case "argo-workspace":
			await page.getByRole("treeitem").filter({ hasText: /^\s*GitOps\s*$/ }).click();
			await page.getByRole("heading", { level: 2, name: "Argo CD Applications", exact: true }).waitFor();
			if (view === "gitops-list") await page.getByRole("radio", { name: "List", exact: true }).click();
			if (view === "flux") {
				await page.getByRole("button", { name: "Expand GitOps", exact: true }).click();
				await page.getByRole("treeitem", { name: /^(?:(?:Expand|Collapse) Flux )?Flux$/ }).click();
				await page.getByRole("heading", { level: 2, name: "Flux Resources", exact: true }).waitFor();
			}
			if (view === "argo-app" || view === "yaml-edit-kyaml") {
				await page.getByRole("button", { name: "Open details for Application root-application in argocd", exact: true }).click();
				await page.getByText("Change navigator", { exact: true }).waitFor();
				if (view === "yaml-edit-kyaml") {
					await page.getByRole("tab",{name:"YAML",exact:true}).click();
					await page.getByRole("combobox",{name:"YAML shape",exact:true}).click();
					await page.getByRole("option",{name:"Apply clean",exact:true}).click();
					await page.getByRole("combobox",{name:"YAML encoding",exact:true}).click();
					await page.getByRole("option",{name:"KYAML",exact:true}).click();
					await page.getByRole("button",{name:"Edit YAML",exact:true}).click();
					await page.getByRole("button",{name:"Format (KYAML)",exact:true}).waitFor();
				}
			}
			if (view === "argo-workspace") {
				await page.getByRole("button", { name: "View resources for platform-argocd", exact: true }).first().click();
				await page.getByRole("heading", { level: 2 }).filter({ hasText: "platform-argocd" }).waitFor();
				await page.getByLabel("GitOps release path").waitFor();
			}
			return;
		case "helm":
		case "helm-list":
		case "helm-release":
			await page.getByRole("treeitem").filter({ hasText: /^\s*Helm\s*$/ }).click();
			await page.getByRole("heading", { level: 2, name: "Helm Releases", exact: true }).waitFor();
			if (view === "helm-list") await page.getByRole("radio", { name: "List", exact: true }).click();
			if (view === "helm-release") {
				const card = page.locator('[data-slot="card"]').filter({ has: page.locator('[data-slot="card-title"]').getByText("metrics-gateway", { exact: true }) });
				await card.getByRole("button", { name: "Details", exact: true }).click();
				await page.getByText("4 tracked, 1 missing, 0 label-only", { exact: true }).waitFor();
				await page.getByRole("button", { name: "Close Helm details", exact: true }).evaluate((button) => {
					const details = button.closest('[data-slot="card"]');
					const viewport = details?.closest(".overflow-y-auto, .overflow-auto");
					if (!(details instanceof HTMLElement) || !(viewport instanceof HTMLElement)) throw new Error("Helm details scroll viewport missing");
					viewport.scrollTop += details.getBoundingClientRect().top - viewport.getBoundingClientRect().top - viewport.clientTop;
				});
				const header = await paletteButton(page).boundingBox();
				if (!header || header.y < 0) throw new Error("Helm details capture scrolled the workspace header out of view");
			}
			return;
	}
}

const output = resolve(process.argv[2] ?? "e2e/artifacts/gpui-visual/web");
await mkdir(output, { recursive: true });
const port = await freePort();
const env = { ...process.env };
delete env.KUBECONFIG;
delete env.ARGV0;
const vite = Bun.spawn([process.execPath, join(process.cwd(), "node_modules/vite/bin/vite.js"), "--host", "127.0.0.1", "--port", String(port), "--strictPort"], { cwd: process.cwd(), env, detached: true, stdout: "pipe", stderr: "pipe" });
const viteLogs = Promise.all([new Response(vite.stdout).text(), new Response(vite.stderr).text()]);
const identity = startIdentity(vite.pid);
let browser: Awaited<ReturnType<typeof chromium.launch>> | undefined;
try {
	await waitFor("Vite", async (timeout) => (await fetch(`http://127.0.0.1:${port}/`, { signal: timeout })).ok);
	browser = await chromium.launch({ executablePath: chromeExecutable(), headless: true });
    for (const view of VIEWS.filter((view) => !process.env.KUBECOVE_VISUAL_VIEWS || process.env.KUBECOVE_VISUAL_VIEWS.split(",").includes(view))) {
		// GPUI's offscreen window renders at scale 2, so the web capture matches it.
		const page = await browser.newPage({ viewport: VIEWPORT, deviceScaleFactor: 2, colorScheme: "dark", reducedMotion: "reduce" });
		page.setDefaultTimeout(readinessTimeoutMs);
		if (view === "design-system") {
			await page.goto(`http://127.0.0.1:${port}/e2e/parity/visual/gallery.html`);
			await page.getByText("Needs attention", { exact: true }).waitFor();
		} else {
			await page.goto(`http://127.0.0.1:${port}/`);
			await page.locator("#workspace-name").fill("Parity mock workspace");
			await page.getByRole("button", { name: "Create workspace", exact: true }).click();
			await page.waitForLoadState("networkidle");
			await show(page, view);
		}
		// Let deferred surfaces and fonts settle before the capture.
		await page.evaluate(() => document.fonts.ready);
		await page.waitForTimeout(800);
		await page.mouse.move(0, VIEWPORT.height - 1);
		await page.screenshot({ path: join(output, `${view}.png`) });
		console.log(`web ${view}`);
		await page.close();
	}
} catch (error) {
	console.error(error);
	process.exitCode = 1;
} finally {
	await browser?.close().catch((error) => { console.error("Could not close the browser:", error); process.exitCode = 1; });
	if (await stopGroup(vite.pid, identity)) await writeFile(join(output, "vite.log"), (await viteLogs).join("\n"));
	else {
		// A Vite group that is still running holds its pipes open, so its logs would never end.
		console.error(`Could not stop Vite process group ${vite.pid}; vite.log is not written`);
		process.exit(1);
	}
}
