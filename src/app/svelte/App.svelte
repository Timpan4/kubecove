<script module lang="ts">
	const loadWorkspaceShell = () => import("./WorkspaceShell.svelte");
	const loadSettings = () => import("./SettingsSurface.svelte");
</script>

<script lang="ts">
	import { onMount, tick, untrack } from "svelte";
	import CopyToast, { copyToast } from "@/components/CopyToast.svelte";
	import { markStartup } from "@/lib/startup-marks";
	import { storageSaveError } from "@/lib/storage-save-error";
	import { useQueryClient } from "@tanstack/svelte-query";
	import { FolderOpen, Settings } from "lucide-svelte";
	import { Button, TooltipProvider } from "@/components/ui/svelte";
	import AppUsageFooter from "./AppUsageFooter.svelte";
	import { browserMockSurfaces } from "./browserMockSurfaces";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import WorkspaceLauncher from "@/features/workspaces/WorkspaceLauncher.svelte";
	import { invalidatePodExecQueries } from "@/features/live-sessions/podExecLifecycle";
	import { setSessionStopErrorReporter } from "@/features/live-sessions/openExecSessions.svelte";
	import { confirmWorkspaceSessionStop, verifyWorkspaceSessionsStopped } from "@/features/live-sessions/workspaceSessionGuard";
	import { canLeaveYamlDraft, clearYamlDraftNotice, hasBlockingDraft, yamlDraftCloseRevision } from "@/features/resource-detail/yamlDraftGuard.svelte";
	import StopExecSessionsDialog from "@/features/live-sessions/StopExecSessionsDialog.svelte";
	import { invalidatePortForwardQueries } from "@/features/live-sessions/portForwardLifecycle";
	import ForegroundLoadingBar from "./ForegroundLoadingBar.svelte";
	import { workspaceStore } from "@/features/workspaces/workspaceStore";
	import { diagnosticLog, setDiagnosticsEnabled } from "@/lib/diagnostics";
	import { kubeconfigSourcesQueryOptions } from "@/lib/kubeconfig-sources-query";
	import { isAppUpdatesEnabled } from "@/lib/release-channel";
	import {
		createTauriClient,
		cancelWorkspaceRequests,
		setBackendDiagnosticsEnabled,
		stopLiveSessionsOutsideScope,
	} from "@/lib/tauri";
	import {
		readPathState,
		writePathState,
		defaultWorkspaceSnapshot,
		type PathStateWorkspaceSnapshot,
	} from "@/lib/path-state";
	import { getSettingsSnapshot, settingsStore } from "@/lib/settings-store";
	import {
		reconcileSavedPortForwardsForScope,
		workspaceScopeContexts,
		type CreateWorkspaceInput,
	} from "@/lib/workspace-model";
	import { isFiniteReadQuery } from "@/lib/finite-read-lifecycle";
	import {
		cancelWorkspaceWork,
		createWorkspaceTransitionCoordinator,
	} from "./workspaceTransition";

	const selectedWorkspace = workspaceStore.selectedWorkspace;
	const diagnosticsClient = createTauriClient();
	const liveSessionClient = createTauriClient();
	const workspaceTransitionClient = createTauriClient();
	const queryClient = useQueryClient();
	type WorkspaceDestination =
		| { type: "open"; workspaceId: string }
		| { type: "create"; input: CreateWorkspaceInput }
		| { type: "launcher" }
		| { type: "context"; clusterContext: string };
	let activeContextOverride = $state<string | null>(null);
	const activeWorkspace = $derived.by(() => {
		const saved = $selectedWorkspace;
		if (!saved || !activeContextOverride || activeContextOverride === saved.scope.clusterContext) {
			return saved;
		}
		const scope = {
			...saved.scope,
			clusterContext: activeContextOverride,
			clusterGroup: undefined,
			namespaces: [],
		};
		return {
			...saved,
			scope,
			portForwards: reconcileSavedPortForwardsForScope(
				saved.portForwards ?? [],
				scope,
			),
		};
	});	// The shell still reads its workspace while it unmounts, after another account or server replaced
	// the saved workspaces.
	let shellWorkspace: typeof activeWorkspace = null;
	const mountedWorkspace = $derived((shellWorkspace = activeWorkspace ?? shellWorkspace));

	let workspaceTransitionPending = $state(false);
	let liveSessionCleanupMessage = $state<string | null>(null);
	let initialWorkspacePathState = $state<PathStateWorkspaceSnapshot | null>(null);
	let launcherView = $state<"workspaces" | "settings">("workspaces");
	let pathStateReady = $state(false);
	let lastDiagnosticsEnabled: boolean | null = null;
	let cleanupSettings: string | undefined;

	const workspaceTransition = createWorkspaceTransitionCoordinator<WorkspaceDestination>({
		suspend: async () => {
			workspaceTransitionPending = true;
			await tick();
		},
		cancel: () =>
			cancelWorkspaceWork(
				() =>
					queryClient.cancelQueries({ predicate: isFiniteReadQuery }),
				async () => {
					await cancelWorkspaceRequests(workspaceTransitionClient);
				},
			),
		apply: (destination) => {
			switch (destination.type) {
				case "open":
					activeContextOverride = null;
					workspaceStore.openWorkspace(destination.workspaceId);
					break;
				case "create":
					activeContextOverride = null;
					workspaceStore.createWorkspace(destination.input);
					break;
				case "launcher":
					activeContextOverride = null;
					workspaceStore.clearSelectedWorkspace();
					break;
				case "context": {
					const saved = $selectedWorkspace;
					activeContextOverride =
						!saved || destination.clusterContext === saved.scope.clusterContext
							? null
							: destination.clusterContext;
					break;
				}
			}
		},
		resume: () => {
			workspaceTransitionPending = false;
		},
		onCancelError: (error) => {
			diagnosticLog("workspace.transition.cancel.error", {
				error: error instanceof Error ? error.message : String(error),
			});
		},
	});

	let navigationRevision = 0;
	setSessionStopErrorReporter((error) => {
		liveSessionCleanupMessage = `Cannot leave this view. ${error.message}`;
	});

	function navigationCheck() {
		const revision = navigationRevision;
		const closeRevision = yamlDraftCloseRevision();
		return () => revision === navigationRevision && closeRevision === yamlDraftCloseRevision();
	}

	// A detail navigation also supersedes any workspace inventory still in flight.
	function beginNavigation() {
		clearYamlDraftNotice();
		navigationRevision++;
		return navigationCheck();
	}
	function reportStopped({ stoppedPortForwards: forwards, stoppedPodExecSessions: execs }: { stoppedPortForwards: number; stoppedPodExecSessions: number }) {
		if (forwards + execs > 0) {
			liveSessionCleanupMessage = `Stopped ${forwards} port ${forwards === 1 ? "forward" : "forwards"} and ${execs} exec ${execs === 1 ? "session" : "sessions"} outside this workspace.`;
		}
	}
	function requestWorkspaceTransition(destination: Extract<WorkspaceDestination, { type: "launcher" | "context" }>) {
		const saved = $selectedWorkspace;
		if (!saved || workspaceTransition.isPending() || hasBlockingDraft()) return;
		const active = navigationCheck();
		const current = () => active() &&
			canLeaveYamlDraft(() => {
				if (active()) requestWorkspaceTransition(destination);
			});
		let allowedClusterContexts: string[] = [];
		if (destination.type === "context") {
			allowedClusterContexts = destination.clusterContext === saved.scope.clusterContext
				? workspaceScopeContexts(saved.scope)
				: [destination.clusterContext];
		}
		const scope = $settingsStore.keepLiveSessionsOnWorkspaceSwitch
			? null
			: { allowedClusterContexts, kubeconfigSourceKey: $settingsStore.kubeconfigSourceKey };
		let stopped = "";
		void confirmWorkspaceSessionStop(liveSessionClient, scope, current, (counts) => {
			if (!active()) return;
			reportStopped(counts);
			stopped = liveSessionCleanupMessage ?? "";
		})
			.then(async (result) => {
				if (!result || !current()) return;
				await workspaceTransition.request(destination, async () => {
					if (!current()) return false;
					await verifyWorkspaceSessionsStopped(liveSessionClient, scope);
					return current();
				});
			})
			.catch((error) => {
				if (active()) {
					const reason = error instanceof Error ? error.message : String(error);
					liveSessionCleanupMessage = [stopped, `Cannot switch workspace. ${reason}`].filter(Boolean).join(" ");
				}
			})
			.finally(() => {
				void invalidatePortForwardQueries((options) => queryClient.invalidateQueries(options));
				void invalidatePodExecQueries((options) => queryClient.invalidateQueries(options));
			});
	}

	// Only the launcher offers open/create. Its previous scope was already reviewed.
	function openWorkspace(workspaceId: string) {
		void workspaceTransition.request({ type: "open", workspaceId });
	}

	function createWorkspace(input: CreateWorkspaceInput) {
		void workspaceTransition.request({ type: "create", input });
	}

	function closeWorkspace() {
		requestWorkspaceTransition({ type: "launcher" });
	}

	function changeWorkspaceContext(clusterContext: string) {
		requestWorkspaceTransition({ type: "context", clusterContext });
	}

	function openLauncherSettings() {
		launcherView = "settings";
	}

	function openWorkspaceLauncher() {
		launcherView = "workspaces";
	}

	function retryWorkspaceLoad() {
		const workspace = $selectedWorkspace;
		if (workspace) {
			const saved = readPathState();
			writePathState({
				version: 1,
				runtime: "svelte",
				launcherView: "workspaces",
				workspace: saved?.workspace?.workspaceId === workspace.id
					? saved.workspace
					: defaultWorkspaceSnapshot(workspace.id),
			});
		}
		window.location.reload();
	}

	onMount(() => storageSaveError.subscribe((message) => {
		if (message) copyToast.set(message);
	}));

	onMount(() => {
		const pathState = readPathState();
		if (pathState?.workspace) {
			initialWorkspacePathState = pathState.workspace;
			workspaceStore.openWorkspace(pathState.workspace.workspaceId);
		} else if (pathState?.launcherView) {
			launcherView = pathState.launcherView;
		}
		pathStateReady = true;
		markStartup("path-restored");
	});

	onMount(() => {
		void queryClient.fetchQuery(kubeconfigSourcesQueryOptions(liveSessionClient))
			.then((sources) => {
				getSettingsSnapshot().setKubeconfigSources(sources);
			})
			.catch((error) => {
				diagnosticLog("kubeconfig.sources.bootstrap.error", {
					error: error instanceof Error ? error.message : String(error),
				});
			});
	});

	function syncDiagnostics(enabled: boolean) {
		setDiagnosticsEnabled(enabled);
		void setBackendDiagnosticsEnabled(diagnosticsClient, enabled).catch((error) => {
			diagnosticLog("diagnostics.backend.toggle.error", {
				error: error instanceof Error ? error.message : String(error),
			});
		});
	}

	$effect(() => {
		const enabled = $settingsStore.debugModeEnabled;
		if (lastDiagnosticsEnabled === enabled) return;
		lastDiagnosticsEnabled = enabled;
		syncDiagnostics(enabled);
	});

	$effect(() => {
		if (!pathStateReady || $selectedWorkspace || workspaceTransitionPending) return;
		writePathState({
			version: 1,
			runtime: "svelte",
			launcherView,
			workspace: null,
		});
	});

	$effect(() => {
		const allowedClusterContexts = untrack(() =>
			activeWorkspace ? workspaceScopeContexts(activeWorkspace.scope) : [],
		);
		const keepLiveSessions =
			$settingsStore.keepLiveSessionsOnWorkspaceSwitch;
		const kubeconfigSourceKey = $settingsStore.kubeconfigSourceKey;
		// Reviewed navigation already stopped exact session IDs. Only a source
		// or retention preference change requires independent scope cleanup.
		const cleanupKey = JSON.stringify([keepLiveSessions, kubeconfigSourceKey]);
		const previous = cleanupSettings;
		if (previous === cleanupKey) return;
		cleanupSettings = cleanupKey;
		beginNavigation();
		if (previous === undefined || keepLiveSessions) return;

		let cancelled = false;
		void stopLiveSessionsOutsideScope(liveSessionClient, {
			allowedClusterContexts,
			kubeconfigSourceKey,
		})
			.then(async (result) => {
				if (cancelled) return;
				await Promise.all([
					invalidatePortForwardQueries((options) =>
						queryClient.invalidateQueries(options),
					),
					invalidatePodExecQueries((options) =>
						queryClient.invalidateQueries(options),
					),
				]);
				reportStopped(result);
			})
			.catch((error) => {
				if (cancelled) return;
				liveSessionCleanupMessage = `Live session cleanup failed: ${error instanceof Error ? error.message : String(error)}`;
			});

		return () => {
			cancelled = true;
		};
	});
</script>

<CopyToast />
{#if browserMockSurfaces}
	<DeferredSurface load={browserMockSurfaces.appEffects} label="browser mock effects" showPending={false}>
		{#snippet children(BrowserMockAppEffects)}
			<BrowserMockAppEffects />
		{/snippet}
	</DeferredSurface>
{/if}

<TooltipProvider>
	{#if workspaceTransitionPending}
	<div class="flex h-full w-full items-center justify-center bg-background text-sm text-muted-foreground">
		Switching workspace…
	</div>
{:else if activeWorkspace}
	<ForegroundLoadingBar />
	<DeferredSurface load={loadWorkspaceShell} label="workspace" onRetry={retryWorkspaceLoad}>
		{#snippet children(WorkspaceShell)}
			<WorkspaceShell
				workspace={mountedWorkspace ?? activeWorkspace}
				isEphemeralContextOverride={activeContextOverride !== null}
				initialPathState={activeContextOverride === null && initialWorkspacePathState?.workspaceId === mountedWorkspace?.id
				? initialWorkspacePathState
				: null}
				onPathStateConsumed={() => (initialWorkspacePathState = null)}
				{liveSessionCleanupMessage}
				onDismissLiveSessionCleanup={() => (liveSessionCleanupMessage = null)}
				{beginNavigation}
				onOpenLauncher={closeWorkspace}
				onChangeClusterContext={changeWorkspaceContext}
			/>
		{/snippet}
	</DeferredSurface>
{:else}
	<div class="flex h-full w-full flex-col overflow-hidden bg-background text-foreground">
		<ForegroundLoadingBar />
		<header class="flex h-12 shrink-0 items-center gap-4 border-b bg-sidebar px-4 [-webkit-app-region:drag]">
			<div class="flex min-w-0 flex-1 items-center gap-2 [-webkit-app-region:no-drag]">
				<span class="truncate whitespace-nowrap font-heading text-sm font-semibold">KubeCove</span>
				<span class="hidden text-xs text-muted-foreground sm:inline">
					{launcherView === "settings" ? "Settings" : "Workspaces"}
				</span>
			</div>
			<div class="flex min-w-0 flex-1 items-center justify-center">
				<span class="truncate whitespace-nowrap text-sm font-semibold">
					{launcherView === "settings" ? "Settings" : "Workspaces"}
				</span>
			</div>
			<div class="flex flex-1 items-center justify-end gap-1 [-webkit-app-region:no-drag]">
				{#if browserMockSurfaces && isAppUpdatesEnabled()}
					<DeferredSurface load={browserMockSurfaces.updateButton} label="update status">
						{#snippet children(UpdateStatusButton)}
							<UpdateStatusButton />
						{/snippet}
					</DeferredSurface>
				{/if}
				{#if launcherView === "settings"}
					<Button
						type="button"
						variant="ghost"
						size="icon"
						aria-label="Open workspaces"
						onclick={openWorkspaceLauncher}
					>
						<FolderOpen />
					</Button>
				{:else}
					<Button
						type="button"
						variant="ghost"
						size="icon"
						aria-label="Open settings"
						onclick={openLauncherSettings}
					>
						<Settings />
					</Button>
				{/if}
			</div>
		</header>

		<main class="min-h-0 flex-1 overflow-y-auto">
			{#if launcherView === "settings"}
				<DeferredSurface load={loadSettings} label="settings">
					{#snippet children(SettingsSurface)}
						<SettingsSurface onBack={openWorkspaceLauncher} />
					{/snippet}
				</DeferredSurface>
			{:else}
				<WorkspaceLauncher {openWorkspace} {createWorkspace} />
			{/if}
		</main>
		<AppUsageFooter />
	</div>
	{/if}
	<StopExecSessionsDialog />
</TooltipProvider>
