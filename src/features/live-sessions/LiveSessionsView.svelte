<script lang="ts">
	import { Copy, Link2, Pencil, Play, Plus, RotateCcw, Square, Trash2 } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Badge,
		Button,
		Card,
		CardContent,
		CardDescription,
		CardHeader,
		CardTitle,
		Checkbox,
		Field,
		FieldLabel,
		Spinner,
		Table,
		TableBody,
		TableCell,
		TableHead,
		TableHeader,
		TableRow,
	} from "@/components/ui/svelte";
	import {
		execControlName,
		findSavedPortForwardSession,
		liveSessionBadgeVariant,
		portForwardControlName,
		portForwardLocalUrl,
		savedPortForwardLabel,
	} from "@/features/live-sessions/helpers";
	import { type LiveSessionRowActions, savedForwardRowId } from "./rowActions.svelte";
	import { podExecCommandText } from "./podExecHelpers";
	import type { PodExecSessionSummary, PortForwardSessionSummary } from "@/lib/types";
	import type { SavedPortForward, SavedWorkspace } from "@/lib/workspace-model";
	import StatGrid from "@/components/StatGrid.svelte";
	import SurfaceFrame from "@/components/SurfaceFrame.svelte";
	import { resetMessages } from "./savedPortForwardReset";
	import SavedPortForwardForm from "./SavedPortForwardForm.svelte";
	import RetainedSessions from "./RetainedSessions.svelte";
	import type { LiveSessionReadItem } from "./liveSessionReadModel";
	import type { SavedPortForwardFormState, SavedPortForwardFormValues } from "./portForwardForms";

	type LiveSessionStatus = {
		query: { data?: unknown; isPending: boolean; isError: boolean; error: unknown };
		actionError: unknown;
		actionMessage: string | null;
		showKubeconfigSourceLabels: boolean;
	};

	type PortForwardViewModel = {
		available: boolean;
		canManagePresets: boolean;
		sessions: PortForwardSessionSummary[];
		title: (session: PortForwardSessionSummary) => string;
		resolution: (session: PortForwardSessionSummary) => string;
		copyUrl: (session: PortForwardSessionSummary) => Promise<boolean>;
		reconnect: (session: PortForwardSessionSummary) => Promise<void>;
		stop: (sessionId: string) => Promise<boolean>;
	};

	type SavedForwardViewModel = {
		workspace: SavedWorkspace;
		autoStart: boolean;
		setAutoStart: (autoStart: boolean) => void;
		startingAll: boolean;
		startAll: () => Promise<void>;
		form: SavedPortForwardFormState;
		kubeconfigSourceKey?: string;
		beginAdd: () => void;
		beginEdit: (portForward: SavedPortForward) => void;
		resetForm: () => void;
		submitForm: () => void;
		delete: (portForward: SavedPortForward) => void;
		start: (portForward: SavedPortForward) => Promise<void>;
		setFormValue: (key: keyof SavedPortForwardFormValues, value: string) => void;
	};

	type PodExecViewModel = {
		available: boolean;
		sessions: PodExecSessionSummary[];
		stop: (sessionId: string) => Promise<boolean>;
	};

	let {
		retained,
		status,
		rows,
		portForwards,
		savedForwards,
		podExec,
	}: {
		retained: LiveSessionReadItem[];
		status: LiveSessionStatus;
		rows: LiveSessionRowActions;
		portForwards: PortForwardViewModel;
		savedForwards: SavedForwardViewModel;
		podExec: PodExecViewModel;
	} = $props();
	const liveSessionsQuery = $derived(status.query);
	const liveSessionActionError = $derived(status.actionError);
	const savedPortForwardActionMessage = $derived(status.actionMessage);
	const showKubeconfigSourceLabels = $derived(status.showKubeconfigSourceLabels);
	const visiblePortForwardSessions = $derived(portForwards.sessions);
	const portForwardSessionTitle = $derived(portForwards.title);
	const portForwardSessionResolution = $derived(portForwards.resolution);
	const copyPortForwardUrl = $derived(portForwards.copyUrl);
	const reconnectPortForward = $derived(portForwards.reconnect);
	const stopPortForwardSession = $derived(portForwards.stop);
	const workspace = $derived(savedForwards.workspace);
	const autoStartSavedPortForwards = $derived(savedForwards.autoStart);
	const setAutoStartSavedPortForwards = $derived(savedForwards.setAutoStart);
	const startingSavedPortForwards = $derived(savedForwards.startingAll);
	const hasSavedForwards = $derived(Boolean(workspace.portForwards?.length));
	const savedStartHintId = $props.id();
	const startAllSavedPortForwards = $derived(savedForwards.startAll);
	const savedPortForwardForm = $derived(savedForwards.form);
	const kubeconfigSourceKey = $derived(savedForwards.kubeconfigSourceKey);
	const beginAddSavedPortForward = $derived(savedForwards.beginAdd);
	const beginEditSavedPortForward = $derived(savedForwards.beginEdit);
	const resetSavedPortForwardForm = $derived(savedForwards.resetForm);
	const submitSavedPortForwardForm = $derived(savedForwards.submitForm);
	const deleteSavedPortForward = $derived(savedForwards.delete);
	const startSavedPortForward = $derived(savedForwards.start);
	const setSavedPortForwardFormValue = $derived(savedForwards.setFormValue);
	const visibleExecSessions = $derived(podExec.sessions);
	const stopExecSession = $derived(podExec.stop);
</script>

<SurfaceFrame icon={Link2} title="Live Sessions" query={liveSessionsQuery} errorLabel="Live sessions unavailable">
	{#if portForwards.canManagePresets}
		<div class="flex flex-wrap items-center justify-between gap-2 rounded-md border bg-background/50 px-3 py-2">
			<Field orientation="horizontal" class="w-auto">
				<FieldLabel class="items-center gap-2 text-xs text-muted-foreground">
					<Checkbox
						checked={autoStartSavedPortForwards}
						aria-label="Auto-start saved port forwards"
						onCheckedChange={setAutoStartSavedPortForwards}
					/>
					Auto-start saved
				</FieldLabel>
			</Field>
			<div class="flex flex-wrap items-center justify-end gap-2">
				{#if !hasSavedForwards}
					<span id={savedStartHintId} class="text-xs text-muted-foreground">Save a Service forward to enable Start saved.</span>
				{/if}
				<Button
					data-start-saved
					type="button"
					variant="outline"
					size="sm"
					aria-describedby={hasSavedForwards ? undefined : savedStartHintId}
					disabled={startingSavedPortForwards || !hasSavedForwards}
					onclick={startAllSavedPortForwards}
				>
					{#if startingSavedPortForwards}
						<Spinner data-icon="inline-start" />
					{:else}
						<Play data-icon="inline-start" />
					{/if}
					Start saved
				</Button>
			</div>
		</div>
	{/if}
		<h2 class="text-sm font-semibold">Current workspace{#if portForwards.available && podExec.available} ({visiblePortForwardSessions.length + visibleExecSessions.length}){/if}</h2>
		<StatGrid
			stats={[
				["Port forwards", portForwards.available ? visiblePortForwardSessions.length : "Unavailable"],
				["Exec sessions", podExec.available ? visibleExecSessions.length : "Unavailable"],
			]}
		/>
		<RetainedSessions items={retained} partial={!portForwards.available || !podExec.available} {showKubeconfigSourceLabels} />
		{#if liveSessionActionError}
			<FriendlyError
				error={liveSessionActionError}
				context={{ operation: "liveSession", fallbackTitle: "Live-session action failed" }}
			/>
		{/if}
		{#if savedPortForwardActionMessage && savedPortForwardForm.mode === "closed"}
			<Alert>
				<AlertTitle>Saved forward</AlertTitle>
				<AlertDescription>{savedPortForwardActionMessage}</AlertDescription>
			</Alert>
		{/if}
	{#if portForwards.available}
		<Card size="sm" elevation="flat">
			<CardHeader>
				<CardTitle>Port forwards</CardTitle>
				<CardDescription>Active local tunnels with guarded stop controls.</CardDescription>
			</CardHeader>
			<CardContent class="p-0">
				<Table class="min-w-[980px] table-fixed text-sm">
					<TableHeader>
						<TableRow>
							{#each ["Target", "Namespace", "Local", "Resolved", "Status", "Actions"] as header}
								<TableHead class="px-3 py-2 text-xs font-semibold uppercase text-muted-foreground">
									{header}
								</TableHead>
							{/each}
						</TableRow>
					</TableHeader>
					<TableBody>
						{#if visiblePortForwardSessions.length === 0}
							<TableRow>
								<TableCell class="px-3 py-8 text-center text-muted-foreground" colspan="6">No active port forwards</TableCell>
							</TableRow>
						{:else}
							{#each visiblePortForwardSessions as session}
								<TableRow>
									<TableCell class="truncate px-3 py-2">
										<div class="truncate font-medium" title={portForwardSessionTitle(session)}>{portForwardSessionTitle(session)}</div>
										<div class="truncate text-xs text-muted-foreground" title={session.clusterContext}>Context: {session.clusterContext}</div>
										{#if showKubeconfigSourceLabels && session.kubeconfigSourceLabel}
											<div class="truncate text-xs text-muted-foreground">{session.kubeconfigSourceLabel}</div>
										{/if}
									</TableCell>
									<TableCell class="truncate px-3 py-2">{session.namespace}</TableCell>
									<TableCell class="truncate px-3 py-2">{portForwardLocalUrl(session)}</TableCell>
									<TableCell class="truncate px-3 py-2" title={portForwardSessionResolution(session)}>{portForwardSessionResolution(session)}</TableCell>
									<TableCell class="truncate px-3 py-2">
										<Badge variant={liveSessionBadgeVariant(session.status)}>{session.status}</Badge>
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
									</TableCell>
									<TableCell class="px-3 py-2">
										<div class="flex flex-wrap gap-1">
											<Button
												type="button"
												variant="outline"
												size="xs"
												aria-label={portForwardControlName("Reconnect", session)}
												disabled={rows.pending(session.id) !== undefined}
												onclick={() => reconnectPortForward(session)}
											>
												<RotateCcw data-icon="inline-start" />
												Reconnect
											</Button>
											<Button
												type="button"
												variant="outline"
												size="xs"
												aria-label={portForwardControlName("Copy", session)}
												disabled={rows.pending(session.id) !== undefined}
												onclick={() => copyPortForwardUrl(session)}
											>
												<Copy data-icon="inline-start" />
												Copy
											</Button>
											<Button
												type="button"
												variant="destructive"
												size="xs"
												aria-label={portForwardControlName("Stop", session)}
												disabled={rows.pending(session.id) !== undefined}
												onclick={() => stopPortForwardSession(session.id)}
											>
												<Square data-icon="inline-start" />
												Stop
											</Button>
										</div>
									</TableCell>
								</TableRow>
							{/each}
						{/if}
					</TableBody>
				</Table>
			</CardContent>
		</Card>
	{/if}
	{#if portForwards.canManagePresets}
		<Card size="sm" elevation="flat">
			<CardHeader class="flex flex-row items-start justify-between gap-3">
				<div class="min-w-0">
					<CardTitle>Saved Service forwards</CardTitle>
					<CardDescription>Launch saved selector-backed Service forwards for this workspace.</CardDescription>
				</div>
				<Button type="button" variant="outline" size="sm" onclick={beginAddSavedPortForward}>
					<Plus data-icon="inline-start" />
					Save forward
				</Button>
			</CardHeader>
			<CardContent class="space-y-3">
				{#if savedPortForwardForm.mode !== "closed"}
					<SavedPortForwardForm
						{workspace}
						{kubeconfigSourceKey}
						form={savedPortForwardForm.values}
						error={savedPortForwardForm.error}
						message={savedPortForwardActionMessage}
						portResetMessage={savedPortForwardForm.portResetField && resetMessages[savedPortForwardForm.portResetField]}
						editing={savedPortForwardForm.mode === "edit"}
						onValue={setSavedPortForwardFormValue}
						onCancel={resetSavedPortForwardForm}
						onSubmit={submitSavedPortForwardForm}
					/>
				{/if}
				<div>
					<Table class="min-w-[980px] table-fixed text-sm">
						<TableHeader>
							<TableRow>
								{#each ["Preset", "Cluster", "Namespace", "Service", "Local", "Status", "Actions"] as header}
									<TableHead class="px-3 py-2 text-xs font-semibold uppercase text-muted-foreground">
										{header}
									</TableHead>
								{/each}
							</TableRow>
						</TableHeader>
						<TableBody>
							{#if (workspace.portForwards ?? []).length === 0}
								<TableRow>
									<TableCell class="px-3 py-8 text-center text-muted-foreground" colspan="7">No saved Service forwards</TableCell>
								</TableRow>
							{:else}
								{#each workspace.portForwards ?? [] as portForward}
								{@const activeSession = findSavedPortForwardSession(portForward, visiblePortForwardSessions, kubeconfigSourceKey)}
									<TableRow>
										<TableCell class="truncate px-3 py-2 font-medium">{savedPortForwardLabel(portForward)}</TableCell>
										<TableCell class="truncate px-3 py-2">{portForward.clusterContext}</TableCell>
										<TableCell class="truncate px-3 py-2">{portForward.namespace}</TableCell>
										<TableCell class="truncate px-3 py-2">Service/{portForward.serviceName}:{portForward.servicePort}</TableCell>
										<TableCell class="truncate px-3 py-2">{activeSession ? portForwardLocalUrl(activeSession) : (portForward.localPort ?? "Auto")}</TableCell>
										<TableCell class="truncate px-3 py-2">
											<div class="flex flex-wrap gap-1">
												{#if activeSession}
													<Badge variant="secondary">active</Badge>
												{/if}
												<Badge variant={liveSessionBadgeVariant(portForward.lastStatus)}>
													{portForward.lastStatus ?? "idle"}
												</Badge>
									</div>
									{#if portForward.lastError}
										<FriendlyError
											mode="compact"
											error={portForward.lastError}
											context={{
												operation: "portForward",
												fallbackTitle: "Port-forward failed",
												partial: true,
											}}
										/>
									{/if}
										</TableCell>
										<TableCell class="px-3 py-2">
											<div class="flex flex-wrap gap-1">
												<Button
													type="button"
													variant="outline"
													size="xs"
													disabled={rows.pending(savedForwardRowId(portForward.id)) !== undefined}
													onclick={() => startSavedPortForward(portForward)}
												>
													<Play data-icon="inline-start" />
													Start
												</Button>
												<Button type="button" variant="outline" size="xs" onclick={() => beginEditSavedPortForward(portForward)}>
													<Pencil data-icon="inline-start" />
													Edit
												</Button>
												<Button type="button" variant="outline" size="xs" onclick={() => deleteSavedPortForward(portForward)}>
													<Trash2 data-icon="inline-start" />
													Delete
												</Button>
											</div>
										</TableCell>
									</TableRow>
								{/each}
							{/if}
						</TableBody>
					</Table>
				</div>
			</CardContent>
		</Card>
	{/if}
		{#if podExec.available}
		<Card size="sm" elevation="flat">
			<CardHeader>
				<CardTitle>Pod exec sessions</CardTitle>
				<CardDescription>Active interactive Pod sessions with guarded stop controls.</CardDescription>
			</CardHeader>
			<CardContent class="p-0">
				<Table class="min-w-[760px] table-fixed text-sm">
					<TableHeader>
						<TableRow>
							{#each ["Pod", "Namespace", "Command", "Status", "Started", "Actions"] as header}
								<TableHead class="px-3 py-2 text-xs font-semibold uppercase text-muted-foreground">
									{header}
								</TableHead>
							{/each}
						</TableRow>
					</TableHeader>
					<TableBody>
						{#if visibleExecSessions.length === 0}
							<TableRow>
								<TableCell class="px-3 py-8 text-center text-muted-foreground" colspan="6">No active exec sessions</TableCell>
							</TableRow>
						{:else}
							{#each visibleExecSessions as session}
								<TableRow>
								<TableCell class="truncate px-3 py-2">
									<div class="truncate font-medium" title={session.podName}>{session.podName}</div>
									<div class="truncate text-xs text-muted-foreground" title={session.clusterContext}>Context: {session.clusterContext}</div>
									{#if showKubeconfigSourceLabels && session.kubeconfigSourceLabel}
										<div class="truncate text-xs text-muted-foreground">{session.kubeconfigSourceLabel}</div>
									{/if}
								</TableCell>
								<TableCell class="truncate px-3 py-2">{session.namespace}</TableCell>
								<TableCell class="truncate px-3 py-2">{podExecCommandText(session.command)}</TableCell>
									<TableCell class="truncate px-3 py-2">{session.status}</TableCell>
									<TableCell class="truncate px-3 py-2"><TimestampText value={session.startedAt} precision="second" /></TableCell>
									<TableCell class="px-3 py-2">
										<Button
											type="button"
											variant="destructive"
											size="xs"
											aria-label={execControlName("Stop", session)}
											disabled={rows.pending(session.id) !== undefined}
											onclick={() => stopExecSession(session.id)}
										>
											<Square data-icon="inline-start" />
											Stop
										</Button>
									</TableCell>
								</TableRow>
							{/each}
						{/if}
					</TableBody>
				</Table>
			</CardContent>
		</Card>
		{/if}
</SurfaceFrame>
