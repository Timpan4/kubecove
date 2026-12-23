<script lang="ts">
	import { Badge, Button } from "@/components/ui/svelte";
	import {
		STORAGE_BINDING_LABELS,
		STORAGE_READ_LABELS,
		type StorageClaimDiagnosis,
		type StorageLink,
		type StorageObject,
		storageObjectLabel,
	} from "@/lib/storage-diagnosis";
	import EvidenceDisclosure from "./EvidenceDisclosure.svelte";
	import { compactToneBadgeClass, incidentToneClass, toneBadgeVariant } from "./detailPresentation";

	let { diagnosis, subject, busy, onOpen }: {
		diagnosis: StorageClaimDiagnosis;
		/** The object whose details are open. It needs no Open button. */
		subject?: StorageObject;
		busy: boolean;
		onOpen?: (object: StorageObject) => void;
	} = $props();

	let evidenceOpen = $state(false);
	const bindingTone = $derived(
		diagnosis.binding === "verified"
			? "success"
			: diagnosis.binding === "mismatch" || diagnosis.binding === "volumeMissing" ? "error" : "neutral",
	);
	const groups = $derived([
		{ title: "Configured", rows: diagnosis.configured },
		{ title: "Observed", rows: diagnosis.observed },
	].filter((group) => group.rows.length > 0));
	const links = $derived(
		[diagnosis.claim, diagnosis.volume, diagnosis.storageClass].filter((link): link is StorageLink => link !== null && !isSubject(link.object)),
	);

	function isSubject(object: StorageObject): boolean {
		return object.kind === subject?.kind && object.name === subject.name && object.namespace === subject.namespace;
	}
</script>

{#snippet openButton(object: StorageObject)}
	{#if onOpen && !isSubject(object)}
		<Button type="button" variant="outline" size="xs" class="max-w-full" disabled={busy}
			aria-label={`Open ${storageObjectLabel(object)}`} onclick={() => onOpen(object)}>
			<span class="truncate">Open {object.kind}</span>
		</Button>
	{/if}
{/snippet}

{#snippet group(title: string, rows: StorageClaimDiagnosis["observed"])}
	<div role="group" aria-label={title}>
		<h4 class="mb-1 font-semibold text-muted-foreground">{title}</h4>
		<dl>
			{#each rows as row, index (index)}
				<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
					<dt class="break-words text-muted-foreground">{row.label}</dt>
					<dd class="break-words font-semibold">{row.value}</dd>
				</div>
			{/each}
		</dl>
	</div>
{/snippet}

{#snippet unreadPods()}
	<p class="py-1.5 text-muted-foreground">{STORAGE_READ_LABELS[diagnosis.consumersState]}. Other Pods may use this claim.</p>
{/snippet}

{#snippet facts()}
	<div class="grid gap-3 @md:grid-cols-2">
		{#each groups as { title, rows } (title)}
			{@render group(title, rows)}
		{/each}
	</div>
	{#if links.length > 0}
		<div role="group" aria-label="Related objects">
			<h4 class="mb-1 font-semibold text-muted-foreground">Related objects</h4>
			{#each links as link (link.object.kind)}
				<div class="flex flex-wrap items-center justify-between gap-2 border-b py-1.5 last:border-b-0">
					<span class="min-w-0 break-all">{storageObjectLabel(link.object)}</span>
					{#if link.state === "read"}{@render openButton(link.object)}{:else}<Badge variant="outline">{STORAGE_READ_LABELS[link.state]}</Badge>{/if}
				</div>
			{/each}
		</div>
	{/if}
	<div role="group" aria-label="Pods using the claim">
		<h4 class="mb-1 font-semibold text-muted-foreground">Pods using the claim</h4>
		{#each diagnosis.consumers as pod (pod.object.name)}
			<div class="flex flex-wrap items-center justify-between gap-2 border-b py-1.5 last:border-b-0">
				<div class="min-w-0">
					<div class="break-all font-semibold">{pod.object.name}</div>
					<div class="break-words text-muted-foreground">
						{pod.phase ?? "Phase not reported"} · {pod.node ? `Node ${pod.node}` : "Not scheduled"} · {pod.ephemeral ? "Ephemeral volume" : "Volume"} {pod.volumes.join(", ")}
					</div>
				</div>
				{@render openButton(pod.object)}
			</div>
		{/each}
		{#if diagnosis.consumersState !== "read"}
			{@render unreadPods()}
		{:else if diagnosis.consumers.length === 0}
			<p class="py-1.5 text-muted-foreground">No Pod in this namespace uses the claim.</p>
		{/if}
	</div>
	{#if diagnosis.events.length > 0}
		<div role="group" aria-label="Related Events">
			<h4 class="mb-1 font-semibold text-muted-foreground">Related Events</h4>
			{#each diagnosis.events as item, index (index)}
				<div class="border-b py-1.5 last:border-b-0">
					<div class="flex flex-wrap justify-between gap-2">
						<span class="font-semibold">{item.event.eventType} · {item.event.reason}</span>
						<span class="text-muted-foreground">{item.event.lastSeen}</span>
					</div>
					<div class="break-words text-muted-foreground">{storageObjectLabel(item.object)}: {item.event.message}</div>
				</div>
			{/each}
		</div>
	{/if}
{/snippet}

<article class="flex flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs" aria-label={`Claim ${diagnosis.claim.object.name}`}>
	<header class="flex flex-wrap items-center gap-2">
		<span class="min-w-0 break-all font-semibold">{diagnosis.claim.object.name}</span>
		<Badge variant="outline">
			{diagnosis.claim.state === "read" ? diagnosis.phase ?? "Phase not reported" : STORAGE_READ_LABELS[diagnosis.claim.state]}
		</Badge>
		{#if diagnosis.claim.state === "read"}
			<Badge variant={toneBadgeVariant(bindingTone)} class={compactToneBadgeClass(bindingTone)}>
				{STORAGE_BINDING_LABELS[diagnosis.binding]}
			</Badge>
		{/if}
	</header>
	{#each diagnosis.findings as finding, index (index)}
		<div class={`flex flex-wrap items-start justify-between gap-2 rounded-md border border-l-4 px-2.5 py-1.5 ${incidentToneClass(finding.severity)}`} data-storage-finding>
			<div class="min-w-0 flex-1 basis-48">
				<div class="font-semibold">{finding.title}</div>
				<div class="mt-1 break-words leading-snug text-muted-foreground">{finding.detail}</div>
			</div>
			{#if finding.next}{@render openButton(finding.next)}{/if}
		</div>
	{:else}
		<p class="text-muted-foreground">
			{diagnosis.unknown.length > 0
				? "No problem found in the evidence that could be read. See Unknown."
				: "No problem found in this read."}
		</p>
	{/each}
	{#if diagnosis.unknown.length > 0}{@render group("Unknown", diagnosis.unknown)}{/if}
	{#if isSubject(diagnosis.claim.object)}
		{@render facts()}
	{:else}
		<!-- Closed evidence must not hide that other Pods may use the claim. Open, it says so itself. -->
		{#if diagnosis.consumersState !== "read" && !evidenceOpen}{@render unreadPods()}{/if}
		<EvidenceDisclosure about={`claim ${diagnosis.claim.object.name}`} bind:open={evidenceOpen}>{@render facts()}</EvidenceDisclosure>
	{/if}
</article>
