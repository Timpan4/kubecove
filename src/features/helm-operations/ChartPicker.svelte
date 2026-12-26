<script lang="ts">
	import { Plus, Search, Upload, X } from "lucide-svelte";
	import { onMount } from "svelte";
	import { Button, Input, Spinner } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import type { HelmChartDetails, HelmChartSearchResult, HelmChartSource, HelmChartVersion } from "@/lib/helm-operations-types";
	import { fetchHelmChart, listHelmChartSources, listHelmChartVersions, loadHelmChartFile, removeHelmChartSource, searchHelmCharts } from "@/lib/tauri-helm-operations";
	import type { TauriClient } from "@/lib/tauri-runtime";
	import ChartSourceForm from "./ChartSourceForm.svelte";
	import SelectedChart from "./SelectedChart.svelte";
	import { chartFileError } from "./helm-operations-model";

	let { client, chart = $bindable(), initialName = "" }: {
		client: TauriClient;
		/** The chart that the session holds. A review names it by its digest. */
		chart: HelmChartDetails | null;
		initialName?: string;
	} = $props();

	const id = $props.id();
	let sources = $state.raw<HelmChartSource[]>([]);
	let sourceId = $state<string | null>(null);
	let adding = $state(false);
	// svelte-ignore state_referenced_locally -- Only the first value fills the field.
	let name = $state(initialName);
	let found = $state.raw<HelmChartSearchResult | null>(null);
	let versions = $state.raw<HelmChartVersion[] | null>(null);
	let version = $state<string | null>(null);
	let busy = $state<string | null>(null);
	let error = $state<string | null>(null);
	let fileInput: HTMLInputElement | undefined = $state();
	/** Another choice makes an answer that is still under way late. */
	let turn = 0;

	const source = $derived(sources.find((candidate) => candidate.id === sourceId));

	async function read<Answer>(doing: string, load: () => Promise<Answer>, use: (answer: Answer) => void) {
		const mine = ++turn;
		busy = doing;
		error = null;
		try {
			const answer = await load();
			if (mine === turn) use(answer);
		} catch (cause) {
			if (mine === turn) error = messageFromError(cause);
		} finally {
			if (mine === turn) busy = null;
		}
	}
	/** Forgets what belongs to the earlier choice. The chart goes too, so the review never uses another one than shown. */
	function forget({ keepVersions = false } = {}) {
		turn += 1;
		busy = null;
		error = null;
		chart = null;
		if (keepVersions) return;
		versions = null;
		version = null;
	}
	function pickSource(next: string | null) {
		forget();
		found = null;
		sourceId = next;
	}
	function pickName(next: string) {
		if (next === name) return;
		forget();
		name = next;
	}
	function approved(next: HelmChartSource) {
		adding = false;
		sources = [...sources.filter((candidate) => candidate.id !== next.id), next];
		pickSource(next.id);
	}
	const remove = (removed: HelmChartSource) => read("Removing the source", () => removeHelmChartSource(client, { sourceId: removed.id }), (next) => {
		sources = next;
		if (sourceId === removed.id) pickSource(null);
	});
	const search = (from: HelmChartSource) => read("Searching charts", () => searchHelmCharts(client, { sourceId: from.id, query: name.trim() }), (answer) => (found = answer));
	function loadVersions(from: HelmChartSource) {
		forget();
		return read("Loading versions", () => listHelmChartVersions(client, { sourceId: from.id, chart: name.trim() }), (answer) => (versions = answer));
	}
	const fetchChart = (from: HelmChartSource, wanted: string) =>
		read("Fetching the chart", () => fetchHelmChart(client, { sourceId: from.id, chart: name.trim(), version: wanted }), (answer) => (chart = answer));

	const base64 = (file: File) => new Promise<string>((resolve, reject) => {
		const reader = new FileReader();
		reader.onload = () => resolve(String(reader.result).split(",")[1] ?? "");
		reader.onerror = () => reject(new Error("The file could not be read."));
		reader.readAsDataURL(file);
	});
	function pickFile(input: HTMLInputElement) {
		const file = input.files?.[0];
		// The same file can be picked again after a refusal.
		input.value = "";
		if (!file) return;
		forget({ keepVersions: true });
		version = null;
		error = chartFileError(file);
		if (error) return;
		void read("Reading the chart file", async () => loadHelmChartFile(client, { fileName: file.name, content: await base64(file) }), (answer) => (chart = answer));
	}

	onMount(() => {
		void read("Reading the approved sources", () => listHelmChartSources(client), (answer) => (sources = answer));
		return () => (turn += 1);
	});
</script>

<fieldset class="flex min-w-0 flex-col gap-3 text-xs">
	<legend class="mb-2 text-sm font-medium">Chart</legend>
	{#if sources.length}
		<div role="radiogroup" aria-label="Chart source" class="flex flex-col gap-1.5">
			{#each sources as entry (entry.id)}
				<div class="flex items-center gap-2 rounded-md border px-3 py-1.5">
					<label class="flex min-w-0 flex-1 flex-wrap items-center gap-x-2">
						<Input type="radio" class="size-4 shrink-0 p-0" name={`${id}-source`} aria-label={entry.name} aria-describedby={`${id}-${entry.id}`} checked={sourceId === entry.id} onchange={() => pickSource(entry.id)} />
						<span class="font-medium">{entry.name}</span>
						<span id={`${id}-${entry.id}`} class="min-w-0 wrap-anywhere text-muted-foreground">{entry.url}{entry.hasCredentials ? ", with credentials" : ""}</span>
					</label>
					<Button type="button" variant="ghost" size="icon-sm" aria-label={`Remove source ${entry.name}`} onclick={() => void remove(entry)}><X /></Button>
				</div>
			{/each}
		</div>
	{:else if !adding}
		<p class="text-muted-foreground">No chart source is approved in this session.</p>
	{/if}
	{#if adding}
		<ChartSourceForm {client} onApproved={approved} onCancel={() => (adding = false)} />
	{:else}
		<div class="flex flex-wrap items-center gap-2">
			<Button type="button" variant="outline" size="sm" onclick={() => (adding = true)}><Plus data-icon="inline-start" />Add chart source</Button>
			<Input {@attach (node: HTMLInputElement) => { fileInput = node; }} type="file" accept=".tgz,.gz" class="hidden" aria-label="Chart file" onchange={(event: Event & { currentTarget: HTMLInputElement }) => pickFile(event.currentTarget)} />
			<Button type="button" variant="outline" size="sm" onclick={() => fileInput?.click()}><Upload data-icon="inline-start" />Choose chart file</Button>
		</div>
	{/if}
	{#if source}
		<div class="flex flex-wrap items-end gap-2">
			<label class="grid min-w-40 flex-1 gap-1 text-muted-foreground">Chart name<Input value={name} autocomplete="off" spellcheck="false" oninput={(event: Event & { currentTarget: HTMLInputElement }) => pickName(event.currentTarget.value)} /></label>
			{#if source.kind === "repository"}<Button type="button" variant="outline" size="sm" disabled={busy !== null} onclick={() => void search(source)}><Search data-icon="inline-start" />Search charts</Button>{/if}
			<Button type="button" variant="outline" size="sm" disabled={busy !== null || !name.trim()} onclick={() => void loadVersions(source)}>Load versions</Button>
		</div>
		{#if found && !versions}
			<div role="group" aria-label="Charts found" class="flex max-h-48 flex-col gap-1 overflow-y-auto rounded-md border p-2">
				{#each found.charts as entry (entry.name)}
					<Button variant="ghost" type="button" class="h-auto justify-start whitespace-normal p-0 rounded-sm px-2 py-1 text-left hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring" onclick={() => { pickName(entry.name); void loadVersions(source); }}>
						<span class="font-medium">{entry.name}</span> <span class="text-muted-foreground">{entry.latestVersion}{entry.deprecated ? ", deprecated" : ""}{entry.description ? `. ${entry.description}` : ""}</span>
					</Button>
				{:else}<p class="px-2 text-muted-foreground">No chart matches this name.</p>{/each}
				{#if found.total > found.charts.length}<p class="px-2 text-muted-foreground">{found.charts.length} of {found.total} charts. Type more of the name to narrow the search.</p>{/if}
			</div>
		{/if}
		{#if versions}
			<div role="radiogroup" aria-label="Chart version" class="flex max-h-48 flex-col gap-1 overflow-y-auto rounded-md border p-2">
				{#each versions as entry, index (entry.version)}
					<label class="flex flex-wrap items-center gap-x-2 px-1 py-0.5">
						<Input type="radio" class="size-4 shrink-0 p-0" name={`${id}-version`} aria-label={entry.version} aria-describedby={`${id}-version-${index}`} checked={version === entry.version} onchange={() => { forget({ keepVersions: true }); version = entry.version; }} />
						<span class="font-medium">{entry.version}</span>
						<span id={`${id}-version-${index}`} class="text-muted-foreground">{entry.appVersion ? `App version ${entry.appVersion}` : ""}{entry.deprecated ? " Deprecated" : ""}</span>
					</label>
				{:else}<p class="px-1 text-muted-foreground">This source has no version of this chart.</p>{/each}
			</div>
			<div><Button type="button" variant="outline" size="sm" disabled={busy !== null || version === null} onclick={() => version !== null && void fetchChart(source, version)}>Fetch chart</Button></div>
		{/if}
	{/if}
	{#if busy}<p role="status" class="flex items-center gap-2 text-muted-foreground"><Spinner class="size-3.5" />{busy}</p>{/if}
	{#if error}<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-destructive">{error}</p>{/if}
	{#if chart}<SelectedChart details={chart} />{/if}
</fieldset>
