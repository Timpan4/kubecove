<script module lang="ts">
	const loadAccessExplanation = () => import("@/features/access-capacity/AccessExplanation.svelte");
</script>

<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import { FolderOpen, KeyRound, Upload } from "lucide-svelte";
	import { onMount, tick, untrack } from "svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { Alert, AlertDescription, AlertTitle, Button, Input, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue, Spinner } from "@/components/ui/svelte";
	import type { AreaDetailProps } from "@/lib/area-props";
	import { type ContainerFilesListing, MAX_CONTAINER_TRANSFER_BYTES } from "@/lib/container-files-types";
	import { messageFromError } from "@/lib/error-redaction";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { isAppError, listContainerFiles } from "@/lib/tauri";
	import type { RbacAccessReviewTarget } from "@/lib/types";
	import ContainerFileList from "./ContainerFileList.svelte";
	import { formatSize, isRunning, parentPath } from "./container-files-model";
	import { createContainerTransferSession, type TransferScope, type TransferSessionState } from "./container-transfer-session";
	import { pickDownloadDestination, streamsToDisk } from "./download-destination";
	import { podContainers } from "./pod-containers.svelte";
	import TransferReview from "./TransferReview.svelte";
	import TransferStatus from "./TransferStatus.svelte";

	let { client, context, kubeconfigEnvVar, target, replaced }: AreaDetailProps = $props();

	const containers = podContainers(useQueryClient(), () => target, () => kubeconfigEnvVar);
	const names = $derived(containers());
	let picked = $state<string | null>(null);
	const container = $derived(picked !== null && names.includes(picked) ? picked : names[0]);

	let section: HTMLDivElement;
	let fileInput = $state<HTMLInputElement>();
	let path = $state("/");
	/** What the last read returned, and the exact container it came from. */
	let shown = $state.raw<{ scope: TransferScope; listing: ContainerFilesListing } | null>(null);
	let failure = $state.raw<{ path: string; kind: string | null; message: string } | null>(null);
	let reading = $state(false);
	/** Nothing runs in the container until the user asks for its files. */
	let opened = $state(false);
	let explaining = $state(false);
	let reads = 0;
	const loading = loadingDelay(() => reading);

	const session = untrack(() => createContainerTransferSession({
		client,
		pickDestination: (fileName) => pickDownloadDestination(client, fileName),
		onUploaded: (scope, directory) => {
			// The new file shows only where the user is looking at its directory.
			if (shown && shown.listing.path === directory && shown.scope.target.container === scope.target.container && !reading) void read(directory);
		},
	}));
	let transfers = $state.raw<TransferSessionState>({ review: null, transfer: null });
	const running = $derived(transfers.transfer !== null && isRunning(transfers.transfer));

	onMount(() => {
		const unsubscribe = session.subscribe((next) => (transfers = next));
		return () => {
			unsubscribe();
			reads += 1;
			session.leave("");
		};
	});
	$effect(() => {
		if (!replaced) return;
		reads += 1;
		reading = false;
		shown = null;
		failure = null;
		untrack(() => session.leave("The Pod was replaced, so this transfer was stopped."));
	});

	async function read(requested: string) {
		if (!container || !target.uid || replaced) return;
		const scope: TransferScope = {
			target: { clusterContext: context, namespace: target.namespace ?? "", podName: target.name, podUid: target.uid, container },
			kubeconfigEnvVar,
		};
		const current = ++reads;
		const fromList = section.querySelector("[data-container-files]")?.contains(document.activeElement);
		opened = true;
		reading = true;
		explaining = false;
		try {
			const listing = await listContainerFiles(client, { ...scope, path: requested });
			if (current !== reads) return;
			shown = { scope, listing };
			failure = null;
			path = listing.path;
			await tick();
			// The opened row is gone, so the keyboard stays with the list.
			if (fromList && current === reads) section.querySelector<HTMLElement>("[data-container-files]")?.focus({ preventScroll: true });
		} catch (cause) {
			if (current !== reads) return;
			shown = null;
			failure = { path: requested, kind: isAppError(cause) ? cause.kind : null, message: messageFromError(cause) };
		} finally {
			if (current === reads) reading = false;
		}
	}
	function pickContainer(name: string) {
		if (name === container) return;
		picked = name;
		path = "/";
		if (opened) {
			shown = null;
			failure = null;
			void read("/");
		}
	}
	function pickedUpload() {
		const file = fileInput?.files?.[0];
		if (fileInput) fileInput.value = "";
		if (file && shown) void session.reviewUpload(shown.scope, shown.listing.path, file);
	}
	/** Moves only the details pane. `scrollIntoView` also shifts the clipped layout around it. */
	function scrollPane(element: Element, edge: "top" | "bottom") {
		let pane = element.parentElement;
		while (pane && !/auto|scroll/.test(getComputedStyle(pane).overflowY)) pane = pane.parentElement;
		if (!pane) return;
		const distance = element.getBoundingClientRect()[edge] - pane.getBoundingClientRect()[edge];
		if (edge === "top" || distance > 0) pane.scrollTop += distance;
	}
	// A new transfer starts below the list, and its Cancel has to be in reach.
	$effect(() => {
		if (!running) return;
		void tick().then(() => {
			const status = section?.querySelector('section[aria-label="Transfer"]');
			if (status) scrollPane(status, "bottom");
		});
	});
	function showDebugContainers() {
		const debug = section.closest('[role="tabpanel"]')?.querySelector<HTMLElement>('section[aria-label="Debug containers"]');
		if (!debug) return;
		scrollPane(debug, "top");
		debug.tabIndex = -1;
		debug.focus({ preventScroll: true });
	}
	const execPermission = $derived<RbacAccessReviewTarget>({ kind: "resource", verb: "create", resource: "pods", subresource: "exec", namespace: target.namespace ?? null, name: target.name });
</script>

<AreaSection title="Container files">
	<div bind:this={section} class="contents">
		{#if replaced}
			<p class="text-muted-foreground">A different Pod has this name now. Open it again to see its files.</p>
		{:else if !target.uid}
			<p class="text-muted-foreground">Files are available once this Pod's details are loaded.</p>
		{:else if !container}
			<p class="text-muted-foreground">This Pod has no container to read files from.</p>
		{:else}
			<div class="flex flex-wrap items-end gap-2">
				<label class="flex min-w-32 flex-col gap-1 text-label font-medium text-muted-foreground">
					Container
					<Select value={container} items={names.map((name) => ({ value: name, label: name }))} onValueChange={pickContainer} disabled={running}>
						<SelectTrigger class="w-full text-foreground" aria-label="File container"><SelectValue /></SelectTrigger>
						<SelectContent>
							<SelectGroup>
								{#each names as name (name)}<SelectItem value={name}>{name}</SelectItem>{/each}
							</SelectGroup>
						</SelectContent>
					</Select>
				</label>
				{#if opened}
					<form class="flex min-w-48 flex-1 items-end gap-2" onsubmit={(event) => { event.preventDefault(); void read(path); }}>
						<label class="flex min-w-0 flex-1 flex-col gap-1 text-label font-medium text-muted-foreground">
							Path
							<Input bind:value={path} aria-label="Container path" class="font-mono text-xs text-foreground" spellcheck="false" autocapitalize="off" autocomplete="off" />
						</label>
						<Button type="submit" variant="outline" size="sm" disabled={reading}>Read directory</Button>
					</form>
					<Input {@attach (node: HTMLInputElement) => { fileInput = node; }} type="file" class="hidden" aria-label="File to upload" onchange={pickedUpload} />
					<Button type="button" variant="outline" size="sm" disabled={!shown || reading || running} onclick={() => fileInput?.click()}><Upload data-icon="inline-start" />Upload file</Button>
				{:else}
					<Button type="button" variant="outline" size="sm" onclick={() => void read("/")}><FolderOpen data-icon="inline-start" />Browse files</Button>
				{/if}
			</div>
			<p class="text-muted-foreground">{opened ? "" : "Browsing runs a read command in the container. "}One transfer can copy up to {formatSize(MAX_CONTAINER_TRANSFER_BYTES)}.</p>
			{#if loading.shown}<p role="status" class="flex items-center gap-2 text-muted-foreground"><Spinner class="size-3" />Reading the directory</p>{/if}
			{#if failure}
				<Alert variant="destructive" class="border-destructive/30 bg-destructive/5">
					<AlertTitle class="wrap-anywhere">{failure.kind === "unsupportedOperation" ? "No file tools in this container" : `Could not read ${failure.path}`}</AlertTitle>
					<AlertDescription class="flex flex-col items-start gap-2 text-foreground/80">
						<div class="wrap-anywhere">{failure.message}</div>
						{#if failure.kind === "unsupportedOperation"}
							<Button type="button" variant="outline" size="xs" onclick={showDebugContainers}>Show debug containers</Button>
						{:else if failure.kind === "forbidden"}
							<Button type="button" variant="outline" size="xs" aria-expanded={explaining} onclick={() => (explaining = !explaining)}><KeyRound data-icon="inline-start" />Explain access</Button>
						{/if}
					</AlertDescription>
				</Alert>
				{#if explaining}
					<DeferredSurface load={loadAccessExplanation} label="access explanation">
						{#snippet children(AccessExplanation)}<AccessExplanation {client} {context} {kubeconfigEnvVar} target={execPermission} />{/snippet}
					</DeferredSurface>
				{/if}
			{/if}
			{#if shown}
				{@const { scope, listing } = shown}
				<ContainerFileList {listing} busy={reading} disabled={running || reading} onOpen={(next) => void read(next)} onDownload={(file, { name }) => void session.reviewDownload(scope, file, name)} />
			{/if}
		{/if}
		{#if transfers.transfer}
			{@const transfer = transfers.transfer}
			<TransferStatus {transfer} onCancel={() => void session.cancel()}
				onReadAgain={replaced || transfer.scope.target.container !== container ? undefined : () => void read(parentPath(transfer.path))} />
		{/if}
	</div>
</AreaSection>

{#if transfers.review}
	<TransferReview view={transfers.review} streams={streamsToDisk(client)} onConfirm={() => void session.confirm()} onOverwrite={(overwrite) => void session.setOverwrite(overwrite)} onClose={session.close} />
{/if}
