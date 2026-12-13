<script lang="ts">
	import {
		AlertTriangle,
		CheckCircle2,
		Download,
		RefreshCw,
		RotateCw,
		X,
	} from "lucide-svelte";
	import { Button, Popover, PopoverContent, PopoverTrigger, buttonClass } from "@/components/ui/svelte";
	import { isAppUpdatesEnabled } from "@/lib/release-channel";
	import { cnfast } from "@/lib/utils";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { canCheckForUpdates, type AppUpdateState } from "@/features/app-updates/store";
	import { canLeaveYamlDraft } from "@/features/resource-detail/yamlDraftGuard.svelte";
	import { appUpdateStore } from "./appUpdateStore";

	const checkedAtFormatter = new Intl.DateTimeFormat(undefined, {
		dateStyle: "medium",
		timeStyle: "short",
	});
	const updatesEnabled = isAppUpdatesEnabled();
	const update = $derived($appUpdateStore);
	let autoOpenedVersion = $state<string | null>(null);
	let panelOpen = $state(false);

	const hasUpdate = $derived(update.status === "available" || update.status === "downloading");
	const autoOpenVersion = $derived(
		updatesEnabled &&
			update.status === "available" &&
			update.availableVersion !== null &&
			update.dismissedVersion !== update.availableVersion
			? update.availableVersion
			: null,
	);
	const checking = loadingDelay(() => update.status === "checking");
	const tooltip = $derived(update.status === "checking" && !checking.shown ? "Check for updates" : updateTooltip(update));

	$effect(() => {
		if (autoOpenVersion !== null && autoOpenedVersion !== autoOpenVersion) panelOpen = true;
	});

	function formatCheckedAt(value: string | null): string {
		if (!value) return "Not checked yet";
		const date = new Date(value);
		return Number.isNaN(date.getTime()) ? "Not checked yet" : checkedAtFormatter.format(date);
	}

	function updateTooltip(state: AppUpdateState): string {
		if (state.status === "available") return "Update available";
		if (state.status === "downloading") return "Downloading update";
		if (state.status === "installed") return "Restart to finish update";
		if (state.status === "error") return "Update check failed";
		if (state.status === "checking") return "Checking for updates";
		return "Check for updates";
	}

	function closePanel() {
		panelOpen = false;
		if (update.availableVersion !== null) autoOpenedVersion = update.availableVersion;
	}

	function handlePanelOpenChange(open: boolean) {
		if (!open && update.availableVersion !== null) autoOpenedVersion = update.availableVersion;
	}

	function dismissAvailableUpdate() {
		if (update.availableVersion) update.dismissUpdate(update.availableVersion);
		closePanel();
	}
</script>

{#if updatesEnabled}
	<div class="relative mr-1 [-webkit-app-region:no-drag]">
		<Popover bind:open={panelOpen} onOpenChange={handlePanelOpenChange}>
			<PopoverTrigger
			type="button"
			class={buttonClass({
				variant: "ghost",
				size: "icon",
				className: "relative size-8 text-muted-foreground",
			})}
			title={tooltip}
			aria-label={tooltip}
			aria-expanded={panelOpen}
		>
			<RotateCw class={cnfast(checking.shown && "animate-spin")} />
			{#if hasUpdate || update.status === "installed"}
				<span class="absolute right-1 top-1 size-2 rounded-full bg-primary"></span>
			{/if}
			</PopoverTrigger>

			<PopoverContent
				align="end"
				class="flex w-96 max-w-[calc(100vw-1rem)] flex-col gap-3"
				role="dialog"
				aria-label="App updates"
			>
				<div class="flex items-center gap-3">
					<div class="flex size-9 shrink-0 items-center justify-center rounded-lg bg-muted">
						{#if update.status === "available"}
							<Download class="size-5" />
						{:else}
							<RefreshCw class="size-5" />
						{/if}
					</div>
					<div class="min-w-0">
						<h2 class="text-base font-semibold text-foreground">
							{update.status === "available" ? `KubeCove ${update.availableVersion} is available.` : "App updates"}
						</h2>
						<div class="text-xs text-muted-foreground">
							Current version {update.currentVersion}
							{#if update.status !== "available" && update.availableVersion} → {update.availableVersion}{/if}
						</div>
					</div>
				</div>

				{#if update.status === "available"}
					<div class="flex flex-col gap-3">
						{#if update.releaseNotes?.trim()}
							<div class="max-h-[min(15rem,40vh)] overflow-y-auto border-y py-2 pr-2 text-[13px] leading-5 [overflow-wrap:anywhere]">
								{#each update.releaseNotes.split(/\r?\n/) as raw}
									{@const line = raw.trim()}
									{#if line.startsWith("### ")}
										<h3 class="mt-3 mb-1 text-xs font-semibold text-muted-foreground first:mt-0">{line.slice(4)}</h3>
									{:else if line.startsWith("- ") || line.startsWith("* ")}
										<div class="flex items-start gap-2 py-0.5">
											<span class="mt-2 size-1 shrink-0 rounded-full bg-muted-foreground"></span>
											<span>{line.slice(2)}</span>
										</div>
									{:else if line}
										<p>{line}</p>
									{/if}
								{/each}
							</div>
						{/if}
						<div class="flex justify-end gap-2">
							<Button type="button" variant="ghost" onclick={dismissAvailableUpdate}>
								<X data-icon="inline-start" />
								Later
							</Button>
							<Button type="button" onclick={() => void update.installUpdate()}>
								<Download data-icon="inline-start" />
								Install
							</Button>
						</div>
					</div>
				{:else if update.status === "downloading"}
					<div class="flex flex-col gap-2">
						<div class="text-sm text-foreground">Downloading update...</div>
						<div class="h-2 overflow-hidden rounded-full bg-muted">
							<div
								class="h-full bg-primary transition-[width]"
								style={`width: ${update.downloadProgress ?? 12}%`}
							></div>
						</div>
						<div class="text-xs text-muted-foreground">
							{update.downloadProgress === null ? "Preparing installer" : `${update.downloadProgress}%`}
						</div>
					</div>
				{:else if update.status === "installed"}
					<div class="flex flex-col gap-3">
						<div class="flex items-center gap-2 text-sm text-foreground">
							<CheckCircle2 data-icon="inline-start" />
							Update installed. Restart KubeCove to finish.
						</div>
						{#if update.errorMessage}
							<div class="flex flex-col gap-2">
								<div class="flex items-center gap-2 text-sm text-destructive">
									<AlertTriangle data-icon="inline-start" />
									Relaunch failed.
								</div>
								<div class="text-xs leading-relaxed text-muted-foreground">{update.errorMessage}</div>
							</div>
						{/if}
						<!-- The restart ends the process without a window close event, so the close guard never runs. -->
						<Button
							type="button"
							onclick={() => {
								if (canLeaveYamlDraft()) void update.relaunchApp();
							}}
						>
							<RefreshCw data-icon="inline-start" />
							Relaunch
						</Button>
					</div>
				{:else if update.status === "upToDate"}
					<div class="flex items-center gap-2 text-sm text-muted-foreground">
						<CheckCircle2 data-icon="inline-start" />
						KubeCove is up to date.
					</div>
				{:else if update.status === "error"}
					<div class="flex flex-col gap-2">
						<div class="flex items-center gap-2 text-sm text-destructive">
							<AlertTriangle data-icon="inline-start" />
							Update check failed.
						</div>
						{#if update.errorMessage}
							<div class="text-xs leading-relaxed text-muted-foreground">{update.errorMessage}</div>
						{/if}
					</div>
				{:else}
					<div class="text-sm text-muted-foreground">
						{checking.shown ? "Checking for updates..." : checking.active ? "" : "Ready to check."}
					</div>
				{/if}

				<div class="flex items-center justify-between gap-3 border-t pt-3">
					<div class="text-xs text-muted-foreground">
						Last checked: {formatCheckedAt(update.lastCheckedAt)}
					</div>
					<Button
						type="button"
						variant="outline"
						size="sm"
						disabled={!canCheckForUpdates(update.status)}
						onclick={() => void update.checkForUpdates({ manual: true })}
					>
						<RefreshCw data-icon="inline-start" />
						Check
					</Button>
				</div>
			</PopoverContent>
		</Popover>
	</div>
{/if}
