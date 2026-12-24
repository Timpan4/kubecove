<script lang="ts">
	import { trackLiveSessionUi } from "@/features/live-sessions/sessionPolling.svelte";
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { Cable, Copy, Play, Square } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Badge,
		Button,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Field,
		FieldDescription,
		FieldGroup,
		FieldLabel,
		Input,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
		Spinner,
	} from "@/components/ui/svelte";
	import {
		extractServicePortOptions,
		parsePortForwardForm,
	} from "@/features/live-sessions/portForwardForms";
	import {
		isPortForwardForResource,
		isReusablePortForwardSession,
		liveSessionBadgeVariant,
		portForwardControlName,
		portForwardLocalUrl,
		podPortNameScheme,
		podPortScheme,
	} from "@/features/live-sessions/helpers";
	import { LiveSessionRowActions } from "@/features/live-sessions/rowActions.svelte";
	import {
		portForwardQueryOptions,
		startResourcePortForward,
		stopPortForward,
	} from "@/features/live-sessions/portForwardLifecycle";
	import { WorkspaceChangedError, workspaceStore } from "@/features/workspaces/workspaceStore";
	import { settingsStore } from "@/lib/settings-store";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { TauriClient } from "@/lib/tauri";
	import type {
		PortForwardSessionSummary,
		ResourceDetailsFull,
		ResourceSummary,
	} from "@/lib/types";
	import { workspaceScopeContexts } from "@/lib/workspace-model";

	let {
		client,
		resource,
		kubeconfigSourceKey,
		containerPorts,
		portsLoading,
		portsAvailable,
		serviceLoading,
		yaml,
		active,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		kubeconfigSourceKey?: string;
		containerPorts?: ResourceDetailsFull["containerPorts"];
		portsLoading: boolean;
		portsAvailable: boolean;
		serviceLoading: boolean;
		yaml?: string;
		active: boolean;
	} = $props();

	const queryClient = useQueryClient();
	trackLiveSessionUi(() => active);
	const selectedWorkspace = workspaceStore.selectedWorkspace;
	const showKubeconfigSourceLabels = $derived(
		$settingsStore.showKubeconfigSourceLabels,
	);
	let remotePort = $state("");
	let localPort = $state("");
	let starting = $state(false);
	const rows = new LiveSessionRowActions();
	let error = $state<unknown>(null);
	let validationMessage = $state("");
	let saveMessage = $state("");
	let saveError = $state<unknown>(null);

	const targetSupported = $derived(
		(resource.kind === "Pod" || resource.kind === "Service") && Boolean(resource.namespace),
	);
	const servicePorts = $derived(resource.kind === "Service" ? extractServicePortOptions(yaml) : []);
	const fieldId = $props.id();
	const knownPorts = $derived(resource.kind === "Pod"
		? (containerPorts ?? []).filter(({ protocol, port }) =>
			protocol === "TCP" && Number.isInteger(port) && port > 0 && port <= 65535)
		: []);
	// One TCP destination per number. Prefer HTTPS, then HTTP, then the first declaration.
	const namedPorts = $derived.by(() => {
		const choices = new Map<number, (typeof knownPorts)[number]>();
		for (const port of knownPorts) {
			const current = choices.get(port.port);
			const scheme = podPortNameScheme(port.name);
			if (!current || (scheme && !podPortNameScheme(current.name)) ||
				(scheme === "https" && podPortNameScheme(current.name) === "http")) {
				choices.set(port.port, port);
			}
		}
		return Array.from(choices.values());
	});
	const podPorts = $derived(portsAvailable && !portsLoading ? namedPorts : []);
	function portName(port: number) {
		return namedPorts.find((p) => p.port === port)?.name;
	}
	const selectedPort = $derived(/^\d+$/.test(remotePort.trim()) ? Number(remotePort) : undefined);
	const sessionsQuery = createQuery<PortForwardSessionSummary[]>(() =>
		portForwardQueryOptions(client, {
			enabled: active,
			refetchInterval: false,
		}),
	);
	const sessionsLoading = loadingDelay(() => sessionsQuery.isFetching);
	const sessions = $derived(
		(sessionsQuery.data ?? []).filter((session) =>
			isPortForwardForResource(session, resource, kubeconfigSourceKey),
		),
	);

	$effect(() => {
		if (resource.kind === "Service" && !remotePort && servicePorts[0]) {
			remotePort = String(servicePorts[0].port);
		}
	});

	async function startForward() {
		if (starting || portsLoading || serviceLoading) return;
		error = null;
		validationMessage = "";
		rows.failure = null;
		saveError = null;
		const parsed = parsePortForwardForm(
			{ remotePort, localPort },
			{ remotePortLabel: resource.kind === "Service" ? "Service port" : "Pod port" },
		);
		if (isValidationMessage(parsed)) {
			validationMessage = parsed;
			return;
		}
		if (!resource.namespace || !targetSupported) {
			error = "Pod or Service target with namespace is required";
			return;
		}
		starting = true;
		try {
			await startResourcePortForward({
				client,
				resource,
				remotePort: parsed.remotePort,
				browserScheme: resource.kind === "Pod" && portsAvailable
					? podPortNameScheme(portName(parsed.remotePort))
					: undefined,
				localPort: parsed.localPort,
				kubeconfigSource: kubeconfigSourceKey,
				invalidateQueries: (options) => queryClient.invalidateQueries(options),
			});
			localPort = "";
		} catch (err) {
			error = err;
		} finally {
			starting = false;
		}
	}

	function saveServicePreset() {
		error = null;
		validationMessage = "";
		saveMessage = "";
		saveError = null;
		if (resource.kind !== "Service" || serviceLoading) return;
		const activeWorkspace = $selectedWorkspace;
		if (!activeWorkspace) {
			saveError = "Open a workspace before saving port-forward presets.";
			return;
		}
		const parsed = parsePortForwardForm(
			{ remotePort, localPort },
			{ remotePortLabel: "Service port" },
		);
		if (isValidationMessage(parsed)) {
			validationMessage = parsed;
			return;
		}
		if (!workspaceScopeContexts(activeWorkspace.scope).includes(resource.cluster)) {
			saveError = "Workspace context must include this Service before saving a preset.";
			return;
		}
		const duplicate = (activeWorkspace.portForwards ?? []).some(
			(portForward) =>
				portForward.clusterContext === resource.cluster &&
				portForward.namespace === resource.namespace &&
				portForward.serviceName === resource.name &&
				portForward.servicePort === parsed.remotePort &&
				portForward.localPort === parsed.localPort,
		);
		if (duplicate) {
			saveMessage = "Preset already saved for this Service.";
			return;
		}
		try {
			workspaceStore.saveSavedPortForward(activeWorkspace.id, {
				clusterContext: resource.cluster,
				namespace: resource.namespace ?? "",
				serviceName: resource.name,
				servicePort: parsed.remotePort,
				localPort: parsed.localPort,
			});
			saveMessage = "Saved Service forward to this workspace.";
		} catch (caught) {
			if (caught instanceof WorkspaceChangedError) validationMessage = caught.message;
			else saveError = caught;
		}
	}

	function stopForward(id: string): Promise<boolean> {
		return rows.run(id, "stop", () =>
			stopPortForward({
				client,
				sessionId: id,
				invalidateQueries: (options) => queryClient.invalidateQueries(options),
			}),
		);
	}

	function podBrowserUrl(session: PortForwardSessionSummary): string | undefined {
		if (session.targetKind !== "Pod" || !isReusablePortForwardSession(session)
			|| session.localAddress !== "127.0.0.1" || !Number.isInteger(session.localPort)
			|| session.localPort < 1 || session.localPort > 65535) return;
		const scheme = session.browserScheme ?? podPortScheme(session.remotePort, portName(session.remotePort));
		if (scheme === "http" || scheme === "https") return `${scheme}://127.0.0.1:${session.localPort}`;
	}

	function copySessionUrl(session: PortForwardSessionSummary, url: string): Promise<boolean> {
		return rows.run(session.id, "copy", async () => {
			await navigator.clipboard?.writeText(url);
		});
	}

	function sessionTitle(session: PortForwardSessionSummary): string {
		return `${session.localAddress}:${session.localPort} -> ${session.targetKind}/${session.targetName}:${session.remotePort}`;
	}

	function isValidationMessage<Value>(value: Value): value is Extract<Value, string> {
		return Object(value) !== value;
	}

	function sessionResolution(session: PortForwardSessionSummary): string {
		if (session.targetKind === "Service") {
			return `Latest Pod used: Pod/${session.resolvedPodName}:${session.resolvedPodPort} (each connection may use a different ready Pod)`;
		}
		return `Pod/${session.resolvedPodName}:${session.resolvedPodPort}`;
	}
</script>

{#if !targetSupported}
	<Empty class="min-h-32 border border-dashed">
		<EmptyHeader>
			<EmptyTitle>Port-forward unavailable</EmptyTitle>
			<EmptyDescription>Choose an exact namespaced Pod or Service target.</EmptyDescription>
		</EmptyHeader>
	</Empty>
{:else}
	<div class="flex flex-col gap-3" aria-busy={serviceLoading}>
		<Alert>
			<Cable />
			<AlertTitle>Guarded port-forward</AlertTitle>
			<AlertDescription>
				Target: {resource.namespace}/{resource.name} ({resource.kind})
			</AlertDescription>
		</Alert>

		<FieldGroup>
			{#if resource.kind === "Service" && servicePorts.length > 0}
				<Field>
					<FieldLabel for={fieldId + "-service"}>Service port</FieldLabel>
					<Select
						value={remotePort || String(servicePorts[0]?.port ?? "")}
						items={servicePorts.map((port) => ({
							value: String(port.port),
							label: port.name ? `${port.name} (${port.port})` : String(port.port),
						}))}
						onValueChange={(value: string) => (remotePort = value)}
					>
						<SelectTrigger id={fieldId + "-service"} class="w-full">
							<SelectValue placeholder="Service port" />
						</SelectTrigger>
						<SelectContent>
							<SelectGroup>
								{#each servicePorts as port (`${port.name ?? "port"}:${port.port}`)}
									<SelectItem value={String(port.port)}>
										{port.name ? `${port.name} (${port.port})` : port.port}
									</SelectItem>
								{/each}
							</SelectGroup>
						</SelectContent>
					</Select>
					<FieldDescription>TCP ports parsed from Service YAML.</FieldDescription>
				</Field>
			{:else}
				<Field>
					<FieldLabel for={fieldId + "-remote"}>{resource.kind === "Service" ? "Service port" : "Pod port"}</FieldLabel>
					<Input id={fieldId + "-remote"} bind:value={remotePort} inputmode="numeric" placeholder="Remote port" />
					{#if podPorts.length}
						<div role="group" aria-label="Container TCP ports" class="flex flex-wrap gap-1">
							{#each podPorts as port (port.port)}
								<Button type="button" size="sm"
									aria-pressed={selectedPort === port.port}
									variant={selectedPort === port.port ? "default" : "outline"}
									onclick={() => (remotePort = String(port.port))}>
									{port.container}{port.name ? ` · ${port.name}` : ""} ({port.port})
								</Button>
							{/each}
						</div>
					{/if}
					<FieldDescription>Remote TCP port to forward.</FieldDescription>
				</Field>
			{/if}
			<Field>
				<FieldLabel for={fieldId + "-local"}>Local port</FieldLabel>
				<Input id={fieldId + "-local"} bind:value={localPort} inputmode="numeric" placeholder="auto" />
				<FieldDescription>Leave blank for automatic selection or enter 1024 to 65535.</FieldDescription>
			</Field>
		</FieldGroup>

		{#if validationMessage}
			<Alert variant="destructive">
				<AlertDescription>{validationMessage}</AlertDescription>
			</Alert>
		{:else if error}
			<FriendlyError
				error={error}
				context={{ operation: "portForward", fallbackTitle: "Port-forward failed" }}
			/>
		{/if}
		{#if saveError}
			<FriendlyError
				error={saveError}
				context={{ operation: "portForward", fallbackTitle: "Preset not saved" }}
			/>
		{/if}
		{#if saveMessage}
			<Alert>
				<AlertTitle>Service preset</AlertTitle>
				<AlertDescription>{saveMessage}</AlertDescription>
			</Alert>
		{/if}
		{#if rows.failure}
			<FriendlyError
				error={rows.failure.error}
				context={{
					operation: "portForward",
					fallbackTitle: rows.failure.action === "copy" ? "Copy failed" : "Port-forward stop failed",
				}}
			/>
		{/if}

		<div class="flex flex-wrap items-center gap-2">
			<Button onclick={startForward} disabled={starting || portsLoading || serviceLoading}>
				{#if starting}
					<Spinner data-icon="inline-start" />
				{:else}
					<Play data-icon="inline-start" />
				{/if}
				Start
			</Button>
			{#if resource.kind === "Service"}
				<Button type="button" variant="outline" onclick={saveServicePreset} disabled={serviceLoading}>Save preset</Button>
			{/if}
			<span class="text-xs text-muted-foreground">
				{portsLoading ? "Loading Pod ports…" : "Local URL appears after session starts."}
			</span>
		</div>

		<div class="flex items-center justify-between gap-2">
			<div class="text-xs font-semibold uppercase text-muted-foreground">Active port-forwards</div>
			{#if sessionsLoading.shown}<Spinner />{/if}
		</div>
		{#if sessions.length === 0}
			<Empty class="min-h-24 border border-dashed">
				<EmptyHeader>
					<EmptyTitle>No port-forwards</EmptyTitle>
					<EmptyDescription>Start a guarded session for this target.</EmptyDescription>
				</EmptyHeader>
			</Empty>
		{:else}
			<div class="flex flex-col gap-2">
				{#each sessions as session (session.id)}
					{@const browserUrl = podBrowserUrl(session)}
					{@const url = browserUrl ?? portForwardLocalUrl(session)}
					<div class="flex flex-wrap items-center justify-between gap-2 rounded-md border bg-background p-3">
						<div class="min-w-0">
							<div class="truncate text-xs font-medium">{sessionTitle(session)}</div>
							<div class="truncate font-mono text-xs text-muted-foreground">
								{url}
							</div>
							<div class="truncate text-xs text-muted-foreground">
								{sessionResolution(session)}
							</div>
							{#if showKubeconfigSourceLabels && session.kubeconfigSourceLabel}
								<div class="truncate text-xs text-muted-foreground">
									{session.kubeconfigSourceLabel}
								</div>
							{/if}
							{#if session.lastError}
								<FriendlyError
									mode="compact"
									error={session.lastError}
									context={{
										operation: "portForward",
										fallbackTitle: "Port-forward failed",
										partial: true,
									}}
								/>
							{/if}
						</div>
						<div class="flex flex-wrap items-center gap-2">
							<Badge variant={liveSessionBadgeVariant(session.status)}>
								{session.status}
							</Badge>
							{#if browserUrl}
								<!-- ADR 0003: even localhost may be an SSH tunnel to a different host. -->
								<Button variant="outline" size="sm" disabled>Open in Browser</Button>
								<span class="text-xs text-muted-foreground">This forward listens on the server.</span>
							{/if}
							<Button
								variant="outline"
								size="sm"
								aria-label={portForwardControlName("Copy", session)}
								onclick={() => copySessionUrl(session, url)}
								disabled={rows.pending(session.id) !== undefined}
							>
								{#if rows.pending(session.id) === "copy"}
									<Spinner data-icon="inline-start" />
								{:else}
									<Copy data-icon="inline-start" />
								{/if}
								Copy
							</Button>
							<Button
								variant="outline"
								size="sm"
								aria-label={portForwardControlName("Stop", session)}
								onclick={() => stopForward(session.id)}
								disabled={rows.pending(session.id) !== undefined}
							>
								{#if rows.pending(session.id) === "stop"}
									<Spinner data-icon="inline-start" />
								{:else}
									<Square data-icon="inline-start" />
								{/if}
								Stop
							</Button>
						</div>
					</div>
				{/each}
			</div>
		{/if}
	</div>
{/if}
