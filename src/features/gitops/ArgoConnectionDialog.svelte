<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { AlertCircle, Link2, RefreshCw, ShieldAlert, X } from "lucide-svelte";
	import { untrack } from "svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Button,
		Dialog,
		DialogContent,
		DialogDescription,
		DialogHeader,
		DialogTitle,
		Field,
		FieldDescription,
		FieldGroup,
		FieldLabel,
		Input,
		SegmentedControl,
		Switch,
		Textarea,
	} from "@/components/ui/svelte";
	import { eligibleArgoProfiles, savedArgoProfileId, upsertArgoProfileInSavedOrder } from "@/lib/argo-connection-policy";
	import { messageFromError } from "@/lib/error-redaction";
	import { argoConnectionStatusQueryOptions } from "@/lib/argo-application-inspection";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys, queryMatchers } from "@/lib/queryKeys";
	import type { SavedArgoProfile } from "@/lib/settings";
	import { settingsStore } from "@/lib/settings-store";
	import {
		connectArgoServer,
		createTauriClient,
		disconnectArgoServer,
		discoverArgoServers,
		forgetArgoCredential,
		previewArgoTunnelTarget,
	} from "@/lib/tauri";
	import type { ArgoConfirmedTarget, ArgoServerEndpoint, ArgoTunnelTargetPreview } from "@/lib/types";
	import {
		argoEndpointLabel,
		argoEndpointUrl,
		argoProfileId,
		connectableArgoServers,
		formatCertificateSha256,
		reconnectRememberedArgoProfile,
		savedArgoProfile,
		type ArgoWorkspaceScope,
	} from "./argo-connection";
	import ArgoProfileSignIn from "./ArgoProfileSignIn.svelte";

	let {
		open = $bindable(false),
		scope,
		workspaceName,
	}: { open?: boolean; scope: ArgoWorkspaceScope; workspaceName?: string } = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	const settings = $derived($settingsStore);
	const profiles = $derived(
		eligibleArgoProfiles(settings.argoProfiles, scope.clusterContext, scope.workspaceId, scope.kubeconfigSourceKey ?? ""),
	);
	const statuses = createQuery(() =>
		argoConnectionStatusQueryOptions(client, {
			profiles,
			queryKey: queryKeys.argoConnectionStatuses(scope.clusterContext, scope.workspaceId, profiles.map((profile) => profile.id), scope.kubeconfigSourceKey),
			enabled: open && profiles.length > 0,
		}),
	);
	const statusById = $derived(new Map(statuses.data ?? []));
	const discoveryKey = $derived(queryKeys.argoServerDiscovery(scope.clusterContext, scope.kubeconfigSourceKey));
	const discovery = createQuery(() => ({
		...finiteRead({
			queryKey: discoveryKey,
			label: "argo.discovery",
			read: (cancellable) => discoverArgoServers(client, scope.clusterContext, scope.kubeconfigSourceKey, cancellable),
		}),
		enabled: open,
		staleTime: 60_000,
	}));
	const discovering = loadingDelay(() => discovery.isPending);
	const servers = $derived(connectableArgoServers(discovery.data));
	const unavailableServers = $derived(discovery.data?.filter((server) => server.unavailableReason) ?? []);

	let sourceChoice = $state<"discovered" | "external" | null>(null);
	const source = $derived(sourceChoice ?? (servers.length > 0 ? "discovered" : "external"));
	let serverChoice = $state<string | null>(null);
	const selectedServer = $derived(servers.find((server) => server.id === serverChoice) ?? servers[0]);
	let schemeChoice = $state<"https" | "http" | null>(null);
	let rootPath = $state("");
	let tlsServerName = $state("");
	let url = $state("");
	let customCa = $state("");
	let insecureTls = $state(false);
	let loginMode = $state<"token" | "local">("token");
	let token = $state("");
	let username = $state("");
	let password = $state("");
	let rememberCredential = $state(false);
	// The saved profile whose row asks for its own credential, and what was typed there.
	let signInId = $state<string | null>(null);
	let signInLocal = $state(false);
	let signInToken = $state("");
	let signInUsername = $state("");
	let signInPassword = $state("");
	type ConnectStep =
		| { kind: "idle" }
		| { kind: "busy"; label: string }
		| { kind: "confirmTarget"; endpoint: ArgoServerEndpoint; saved?: SavedArgoProfile; preview: ArgoTunnelTargetPreview; argoLabeled: boolean }
		// reconfirm offers a fresh tunnel preview when a remembered tunnel profile failed to reconnect.
		| { kind: "failed"; message: string; reconfirm?: SavedArgoProfile };
	let step = $state<ConnectStep>({ kind: "idle" });
	const busy = $derived(step.kind === "busy" ? step.label : null);

	function fail(message: string, reconfirm?: SavedArgoProfile) {
		step = { kind: "failed", message, reconfirm };
	}

	function clearSignInSecrets() {
		signInToken = "";
		signInUsername = "";
		signInPassword = "";
	}

	// Also drops that profile's pending tunnel confirmation, which would otherwise sign in without a credential.
	function closeSignIn() {
		if (step.kind === "confirmTarget" && step.saved && step.saved.id === signInId) step = { kind: "idle" };
		signInId = null;
		clearSignInSecrets();
	}

	// A closed dialog keeps no credential typed for a saved profile.
	$effect(() => {
		if (!open) untrack(() => {
			closeSignIn();
			if (step.kind === "confirmTarget") step = { kind: "idle" };
		});
	});

	function credential(local: boolean, typedToken: string, typedUsername: string, typedPassword: string) {
		return local ? { username: typedUsername || undefined, password: typedPassword || undefined } : { token: typedToken || undefined };
	}

	// A saved profile signs in with its keyring credential or the one typed in its own row. The
	// new-connection form's credential and TLS choices may be meant for another server.
	// A saved profile without a remembered credential connects only through its open row.
	function hasSignInFor(saved: SavedArgoProfile) {
		return Boolean(saved.rememberCredential) || saved.id === signInId;
	}

	function savedCredential(saved: SavedArgoProfile) {
		return saved.id === signInId ? credential(signInLocal, signInToken, signInUsername, signInPassword) : {};
	}

	function draftEndpoint(): ArgoServerEndpoint | null {
		if (source === "external") return url.trim() ? { kind: "externalHttps", url: url.trim() } : null;
		const discovered = selectedServer?.endpoint;
		if (discovered?.kind !== "serviceTunnel") return null;
		return {
			...discovered,
			scheme: schemeChoice ?? discovered.scheme,
			rootPath: rootPath.trim() || discovered.rootPath,
			tlsServerName: tlsServerName.trim() || discovered.tlsServerName,
		};
	}
	const endpoint = $derived(draftEndpoint());
	const hasCredential = $derived(loginMode === "token" ? Boolean(token) : Boolean(username && password));

	function selectServer(id: string) {
		serverChoice = id;
		schemeChoice = null;
		rootPath = "";
		tlsServerName = "";
	}

	function isArgoLabeled(target: ArgoServerEndpoint) {
		return servers.some(
			(server) =>
				server.endpoint?.kind === "serviceTunnel" &&
				target.kind === "serviceTunnel" &&
				server.namespace === target.namespace &&
				server.name === target.serviceName &&
				server.argoLabeled,
		);
	}

	function refreshStatuses() {
		void queryClient.invalidateQueries({ predicate: queryMatchers.argoConnectionStatuses() });
	}

	// Credentials cross a private tunnel only after the user confirms its Pod and certificate.
	async function startConnect(target: ArgoServerEndpoint, saved?: SavedArgoProfile) {
		if (step.kind === "busy") return;
		if (target.kind === "externalHttps") return connect(target, saved);
		step = { kind: "busy", label: "Checking the tunnel target…" };
		try {
			const preview = await previewArgoTunnelTarget(client, scope.clusterContext, target, scope.kubeconfigSourceKey);
			// The row may have closed while the preview ran, as when the dialog closes. Its
			// confirmation would then connect without a credential.
			if (!open || (saved && !hasSignInFor(saved))) {
				step = { kind: "idle" };
				return;
			}
			step = { kind: "confirmTarget", endpoint: target, saved, preview, argoLabeled: isArgoLabeled(target) };
		} catch (caught) {
			fail(messageFromError(caught));
			void queryClient.invalidateQueries({ queryKey: discoveryKey });
		}
	}

	async function connect(target: ArgoServerEndpoint, saved?: SavedArgoProfile, confirmedTarget?: ArgoConfirmedTarget) {
		if (saved && !hasSignInFor(saved)) {
			fail("Enter this profile's credential in its row, then sign in.");
			return;
		}
		// The row stays editable while its tunnel target waits for confirmation, as in GPUI.
		if (saved && !saved.rememberCredential && !(signInLocal ? signInUsername && signInPassword : signInToken)) {
			fail("Enter a token or local username and password before connecting.");
			return;
		}
		step = { kind: "busy", label: "Connecting…" };
		const formTls = !saved && target.kind === "externalHttps";
		const request = {
			id: saved?.id ?? savedArgoProfileId(profiles, target) ?? argoProfileId(scope, target),
			serverUrl: argoEndpointUrl(target),
			endpoint: target,
			...(saved ? savedCredential(saved) : credential(loginMode === "local", token, username, password)),
			insecureTls: formTls && insecureTls,
			customCaPem: formTls && customCa ? [...new TextEncoder().encode(customCa)] : undefined,
			rememberCredential: saved ? Boolean(saved.rememberCredential) : rememberCredential,
			clusterContext: scope.clusterContext,
			kubeconfigEnvVar: scope.kubeconfigSourceKey,
			workspaceId: scope.workspaceId,
			confirmedTarget,
		};
		// Submitted credentials leave component state when they are sent, as in GPUI, so a
		// correction typed while the request runs survives its failure. A saved profile's
		// sign-in leaves the new-connection form as it was.
		if (saved) clearSignInSecrets();
		else {
			token = "";
			username = "";
			password = "";
			customCa = "";
		}
		try {
			const result = await connectArgoServer(client, request);
			const profile = savedArgoProfile(result);
			if (profile) settings.updateArgoProfiles((stored) => upsertArgoProfileInSavedOrder(stored, profile, saved?.id));
			if (saved && saved.id === signInId) closeSignIn();
			refreshStatuses();
			step = { kind: "idle" };
		} catch (caught) {
			fail(messageFromError(caught));
			// A rejected tunnel target is usually a replaced Pod; refetch so the next preview is current.
			if (confirmedTarget) void queryClient.invalidateQueries({ queryKey: discoveryKey });
		}
	}

	async function reconnect(profile: SavedArgoProfile) {
		if (step.kind === "busy") return;
		if (!profile.rememberCredential) {
			if (signInId !== profile.id) {
				closeSignIn();
				signInId = profile.id;
			}
			return;
		}
		await runProfileAction("Reconnecting…", () => reconnectRememberedArgoProfile(client, scope, profile), profile.endpoint.kind === "serviceTunnel" ? profile : undefined);
	}

	function disconnect(profile: SavedArgoProfile) {
		return runProfileAction("Disconnecting…", () => disconnectArgoServer(client, profile.id));
	}

	function forget(profile: SavedArgoProfile) {
		if (signInId === profile.id) closeSignIn();
		return runProfileAction("Forgetting…", async () => {
			await disconnectArgoServer(client, profile.id);
			await forgetArgoCredential(client, { ...profile, url: argoEndpointUrl(profile.endpoint), transport: "connected" });
			settings.updateArgoProfiles((stored) => stored.filter((item) => item.id !== profile.id));
		});
	}

	async function runProfileAction<Result>(label: string, task: () => Promise<Result>, reconfirm?: SavedArgoProfile) {
		if (step.kind === "busy") return;
		step = { kind: "busy", label };
		try {
			await task();
			refreshStatuses();
			step = { kind: "idle" };
		} catch (caught) {
			fail(messageFromError(caught), reconfirm);
		}
	}
</script>

<Dialog {open} onOpenChange={(value: boolean) => (open = value)}>
	<DialogContent class="max-h-[90vh] max-w-xl overflow-y-auto">
		<DialogHeader>
			<div class="flex items-center gap-3 border-b pb-3">
				<Link2 class="size-5 shrink-0" />
				<div class="min-w-0 flex-1">
					<DialogTitle>Connect Argo CD</DialogTitle>
					<DialogDescription>{workspaceName || "Current workspace"} · {scope.clusterContext}</DialogDescription>
				</div>
				<Button type="button" variant="ghost" size="icon" aria-label="Close connection" onclick={() => (open = false)}><X /></Button>
			</div>
		</DialogHeader>

		{#if profiles.length > 0}
			<section class="flex flex-col gap-2" aria-label="Saved Argo CD connections">
				{#each profiles as profile (profile.id)}
					{@const status = statusById.get(profile.id)}
					<div class="flex flex-wrap items-center justify-between gap-2 rounded-md border p-2 text-sm">
						<div class="min-w-0">
							<p class="truncate font-mono text-xs">{argoEndpointLabel(profile.endpoint)}</p>
							<p class="text-xs text-muted-foreground">
								{status?.connected ? `Connected${status.username ? ` as ${status.username}` : ""}` : "Not connected"}{profile.rememberCredential ? " · reconnects automatically" : ""}
							</p>
						</div>
						<div class="flex items-center gap-1">
							{#if status?.connected}
								<Button size="sm" variant="ghost" type="button" disabled={busy !== null} onclick={() => disconnect(profile)}>Disconnect</Button>
							{:else}
								<Button size="sm" type="button" disabled={busy !== null} onclick={() => reconnect(profile)}>Reconnect</Button>
							{/if}
							<Button size="sm" variant="ghost" type="button" disabled={busy !== null} onclick={() => forget(profile)}>Forget</Button>
						</div>
						{#if signInId === profile.id && !status?.connected}
							<ArgoProfileSignIn
								label={argoEndpointLabel(profile.endpoint)}
								external={profile.endpoint.kind === "externalHttps"}
								bind:local={signInLocal}
								bind:token={signInToken}
								bind:username={signInUsername}
								bind:password={signInPassword}
								busy={busy !== null}
								onSubmit={() => startConnect(profile.endpoint, profile)}
								onCancel={closeSignIn}
							/>
						{/if}
					</div>
				{/each}
			</section>
		{/if}

		<FieldGroup>
			{#if step.kind !== "confirmTarget"}
				<div class="flex flex-wrap items-center justify-between gap-2">
					<h3 class="text-sm font-semibold">Server</h3>
					<SegmentedControl
						size="md"
						value={source}
						options={[
							{ value: "discovered", label: "Service tunnel" },
							{ value: "external", label: "External URL" },
						]}
						onChange={(value: "discovered" | "external") => (sourceChoice = value)}
						ariaLabel="Argo CD server source"
					/>
				</div>

				{#if source === "discovered"}
					{#if discovering.active}
						{#if discovering.shown}<p class="text-sm text-muted-foreground">Looking for Argo CD in this cluster…</p>{/if}
					{:else if discovery.isError}
						<Alert variant="destructive">
							<AlertCircle />
							<AlertTitle>Discovery failed</AlertTitle>
							<AlertDescription>
								<p>{messageFromError(discovery.error)}</p>
								<Button class="mt-2" size="sm" variant="outline" type="button" onclick={() => discovery.refetch()}><RefreshCw />Retry</Button>
							</AlertDescription>
						</Alert>
					{:else if servers.length === 0}
						<p class="text-sm text-muted-foreground">
							No Argo CD API server Service was found in the namespaces you can read. Core (headless) installs run without the API server, so there is nothing to connect to. The Kubernetes transport still lists Applications and runs refresh and sync. If the server runs elsewhere, use an external URL.
						</p>
					{:else}
						<div class="flex flex-wrap items-end gap-3">
							<Field class="min-w-44 flex-1">
								<FieldLabel for="argo-service">Kubernetes service</FieldLabel>
								<!-- Keep the options inside the dialog's input boundary. -->
								<select id="argo-service" class="h-7 w-full min-w-0 rounded-md border border-input bg-input/30 px-2 text-xs focus-visible:ring-2 focus-visible:ring-ring" value={selectedServer?.id} onchange={(event) => selectServer(event.currentTarget.value)}>
									{#each servers as server (server.id)}
										{#if server.endpoint?.kind === "serviceTunnel"}
											<option class="bg-popover" value={server.id}>{server.namespace}/{server.name}:{server.endpoint.servicePort}{server.argoLabeled ? "" : " · No Argo CD label"}</option>
										{/if}
									{/each}
								</select>
							</Field>
							<div class="flex flex-col gap-2">
								<FieldLabel>Protocol</FieldLabel>
								<SegmentedControl
									value={schemeChoice ?? (selectedServer?.endpoint?.kind === "serviceTunnel" ? (selectedServer.endpoint.scheme as "https" | "http") : "https")}
									options={[{ value: "https", label: "HTTPS" }, { value: "http", label: "HTTP" }]}
									onChange={(value: "https" | "http") => (schemeChoice = value)}
									ariaLabel="Tunnel protocol"
								/>
							</div>
						</div>
						{#if selectedServer && !selectedServer.argoLabeled}
							<p class="text-sm text-destructive">No Argo CD label</p>
						{/if}
						{#if endpoint?.kind === "serviceTunnel" && endpoint.scheme === "http"}
							<p class="text-sm text-destructive">HTTP sends credentials without TLS. Any pod behind this service can receive them.</p>
						{/if}
						<details class="text-sm">
							<summary class="cursor-pointer text-muted-foreground">Advanced</summary>
							<div class="mt-3 flex flex-col gap-3">
								<FieldDescription>Protocol is detected from argocd-cmd-params-cm. HTTPS pins the certificate you confirm.</FieldDescription>
								<Field><FieldLabel for="argo-root-path">Root path</FieldLabel><Input id="argo-root-path" bind:value={rootPath} placeholder={selectedServer?.endpoint?.kind === "serviceTunnel" ? (selectedServer.endpoint.rootPath ?? "/") : "/"} /></Field>
								<Field><FieldLabel for="argo-tls-server-name">TLS server name</FieldLabel><Input id="argo-tls-server-name" bind:value={tlsServerName} placeholder="<service>.<namespace>.svc" /></Field>
							</div>
						</details>
					{/if}
					{#if unavailableServers.length > 0}
						<details class="text-sm">
							<summary class="cursor-pointer text-muted-foreground">{unavailableServers.length} unavailable Argo CD Service{unavailableServers.length === 1 ? "" : "s"}</summary>
							<ul class="mt-2 flex flex-col gap-1">
								{#each unavailableServers as server (server.id)}
									<li class="text-xs"><span class="font-mono">{server.namespace}/{server.name}</span>: {server.unavailableReason}</li>
								{/each}
							</ul>
						</details>
					{/if}
				{:else}
					<Field>
						<FieldLabel for="argo-url">Argo CD server URL</FieldLabel>
						<Input id="argo-url" bind:value={url} type="url" placeholder="https://argocd.example.com" />
					</Field>
					<details class="text-sm">
						<summary class="cursor-pointer text-muted-foreground">Advanced</summary>
						<div class="mt-3 flex flex-col gap-3">
							<Field><FieldLabel for="argo-custom-ca">Custom CA PEM (session only)</FieldLabel><Textarea id="argo-custom-ca" bind:value={customCa} rows={3} autocomplete="off" /></Field>
							<Field orientation="horizontal"><FieldLabel>Accept invalid TLS certificate for this session</FieldLabel><Switch checked={insecureTls} onCheckedChange={(value) => (insecureTls = value)} /></Field>
							{#if insecureTls}
								<Alert variant="destructive"><ShieldAlert /><AlertTitle>Insecure session</AlertTitle><AlertDescription>Certificate validation is disabled and never saved.</AlertDescription></Alert>
							{/if}
						</div>
					</details>
				{/if}

				<div class="flex flex-wrap items-center justify-between gap-2 border-t pt-3">
					<h3 class="text-sm font-semibold">Authentication</h3>
					<SegmentedControl
						value={loginMode}
						options={[
							{ value: "token", label: "Token" },
							{ value: "local", label: "Local login" },
						]}
						onChange={(value: "token" | "local") => (loginMode = value)}
						ariaLabel="Argo CD sign-in method"
					/>
				</div>
				{#if loginMode === "token"}
					<Field><FieldLabel for="argo-token">Argo CD token</FieldLabel><Input id="argo-token" bind:value={token} type="password" autocomplete="off" /></Field>
				{:else}
					<Field><FieldLabel for="argo-username">Username</FieldLabel><Input id="argo-username" bind:value={username} autocomplete="username" /></Field>
					<Field><FieldLabel for="argo-password">Password</FieldLabel><Input id="argo-password" bind:value={password} type="password" autocomplete="current-password" /></Field>
				{/if}
				<Field orientation="horizontal">
					<div class="min-w-0 flex-1">
						<FieldLabel>Remember credential in native keyring</FieldLabel>
						<FieldDescription>Reconnects automatically when this workspace opens.</FieldDescription>
					</div>
					<Switch checked={rememberCredential} onCheckedChange={(value) => (rememberCredential = value)} aria-label="Remember credential in native keyring" />
				</Field>
			{:else}
				{@const confirmation = step}
				<Alert variant={confirmation.argoLabeled && confirmation.preview.certificateSha256 ? "default" : "destructive"}>
					<ShieldAlert />
					<AlertTitle>Confirm tunnel target</AlertTitle>
					<AlertDescription>
						<p>Your Argo CD credential will be sent to this workload. A workload behind this Service can receive it.</p>
						<dl class="my-2 grid grid-cols-[auto_minmax(0,1fr)] break-all gap-x-3 font-mono text-xs">
							<dt>Endpoint</dt><dd>{argoEndpointLabel(confirmation.endpoint)}</dd>
							<dt>Namespace</dt><dd>{confirmation.preview.namespace}</dd>
							<dt>Service</dt><dd>{confirmation.preview.serviceName}</dd>
							<dt>Pod</dt><dd>{confirmation.preview.podName}</dd>
							{#if confirmation.preview.certificateSha256}
								<dt>Certificate</dt><dd class="break-all">SHA-256 {formatCertificateSha256(confirmation.preview.certificateSha256)}</dd>
							{/if}
						</dl>
						{#if !confirmation.argoLabeled}
							<p class="font-medium">This Service does not carry the standard Argo CD label (app.kubernetes.io/part-of=argocd). Continue only if you recognise it as your Argo CD server.</p>
						{/if}
						{#if confirmation.preview.certificateSha256}
							<p>Only this certificate is accepted later. If Argo CD replaces it, you confirm again.</p>
						{:else}
							<p>HTTP sends credentials without TLS. Any pod behind this service can receive them.</p>
						{/if}
					</AlertDescription>
				</Alert>
				<div class="flex flex-wrap justify-end gap-2 border-t pt-3">
					<Button type="button" variant="outline" onclick={() => (step = { kind: "idle" })}>Back</Button>
					<Button
						type="button"
						onclick={() =>
							connect(confirmation.endpoint, confirmation.saved, {
								namespace: confirmation.preview.namespace,
								serviceName: confirmation.preview.serviceName,
								podName: confirmation.preview.podName,
								certificateSha256: confirmation.preview.certificateSha256,
							})}>Confirm and connect</Button
					>
				</div>
			{/if}
			{#if step.kind === "failed"}
				<Alert variant="destructive">
					<AlertCircle />
					<AlertTitle>Connection failed</AlertTitle>
					<AlertDescription>
						<p>{step.message}</p>
						{#if step.reconfirm}
							{@const profile = step.reconfirm}
							<Button class="mt-2" size="sm" variant="outline" type="button" onclick={() => startConnect(profile.endpoint, profile)}>Confirm target again</Button>
						{/if}
					</AlertDescription>
				</Alert>
			{/if}
			{#if step.kind !== "confirmTarget"}
				<div class="flex flex-wrap justify-end gap-2 border-t pt-3">
					<Button type="button" variant="ghost" onclick={() => (open = false)}>Cancel</Button>
					<Button type="button" disabled={busy !== null || !endpoint || !hasCredential} onclick={() => endpoint && startConnect(endpoint)}>
						{busy ?? (endpoint?.kind === "serviceTunnel" ? "Review connection" : "Connect")}
					</Button>
				</div>
			{/if}
		</FieldGroup>
	</DialogContent>
</Dialog>
