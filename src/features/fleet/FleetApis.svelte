<script lang="ts">
	import { Button, Input, Spinner } from "@/components/ui/svelte";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { apiFacts, apiSummary, evidenceLine, evidenceNote, type FleetApiRead, tableNote } from "./fleet-model";
	import { fleetObjectTitle } from "./fleet-objects";
	import FleetFacts from "./FleetFacts.svelte";
	import FleetGaps from "./FleetGaps.svelte";
	import FleetSection from "./FleetSection.svelte";

	let { reads, ready, onCheck, onOpen }: {
		/** The contexts that are shown. Null before the user asked for a check. */
		reads: readonly FleetApiRead[] | null;
		ready: boolean;
		/** Without a version, each context is checked against the minor version after its own. */
		onCheck: (targetVersion: string | undefined) => void;
		onOpen: (object: DeliveryObjectRef) => void;
	} = $props();

	const base = $props.id();
	let target = $state("");

	function check(event: SubmitEvent) {
		event.preventDefault();
		onCheck(target.trim() || undefined);
	}
</script>

<FleetSection name="API compatibility">
	<form class="flex flex-wrap items-end gap-2" onsubmit={check}>
		<div class="grid gap-1">
			<label for={`${base}-target`} class="font-medium">Target version</label>
			<Input id={`${base}-target`} class="w-36" placeholder="Next version" autocomplete="off" bind:value={target} />
		</div>
		<Button type="submit" variant="outline" disabled={!ready}>Check API versions</Button>
	</form>
	<p class="text-muted-foreground">
		{reads ? "" : "Nothing is read before you check. "}A served API version or a stored object is no evidence of use, and evidence can be old.
	</p>
	{#each reads ?? [] as read (read.context)}
		<div role="group" aria-label={`API versions of ${read.context}`} class="flex min-w-0 flex-col gap-2 rounded-md border bg-background/70 p-3">
			<h4 class="text-sm font-semibold wrap-anywhere">{read.context}</h4>
			{#if read.state === "reading"}
				<div class="flex items-center gap-2 text-muted-foreground"><Spinner /><p class="wrap-anywhere">Reading {read.context}</p></div>
			{:else if read.state === "failed"}
				<p role="alert" class="rounded-md border border-destructive/30 bg-destructive/5 p-2 wrap-anywhere">{read.message}</p>
			{:else}
				{@const { report } = read}
				{@const note = tableNote(report)}
				<p>{apiSummary(report)}</p>
				{#if note}<p class="text-muted-foreground">{note}</p>{/if}
				<FleetGaps gaps={report.gaps} />
				{#if report.apis.length > 0}
					<div class="grid gap-2 @3xl:grid-cols-2">
						{#each report.apis as api (`${api.apiVersion} ${api.kind}`)}
							{@const missing = evidenceNote(api)}
							<div role="group" aria-label={`${api.apiVersion} ${api.kind} on ${read.context}`} class="flex min-w-0 flex-col gap-2 rounded-md border p-3">
								<h5 class="font-semibold wrap-anywhere">{api.apiVersion} {api.kind}</h5>
								<FleetFacts facts={apiFacts(api, report.targetVersion)} />
								{#if api.evidence.length > 0}
									<div>
										<p aria-hidden="true" class="mb-1 font-medium text-muted-foreground">Evidence of use</p>
										<ul aria-label="Evidence of use" class="flex flex-col gap-1">
											{#each api.evidence as evidence, index (index)}
												<li>
													<Button variant="ghost"
														type="button"
														class="h-auto justify-start whitespace-normal p-0 cursor-pointer rounded-sm text-left underline decoration-muted-foreground/50 underline-offset-2 wrap-anywhere hover:decoration-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
														aria-label={`Open ${fleetObjectTitle(evidence.object)}`}
														onclick={() => onOpen(evidence.object)}
													>{evidenceLine(evidence)}</Button>
												</li>
											{/each}
										</ul>
									</div>
								{/if}
								{#if missing}<p class="text-muted-foreground">{missing}</p>{/if}
							</div>
						{/each}
					</div>
				{/if}
			{/if}
		</div>
	{/each}
</FleetSection>
