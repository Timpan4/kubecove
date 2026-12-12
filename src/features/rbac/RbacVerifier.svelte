<script lang="ts">
	import { ShieldCheck } from "lucide-svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { Button, Input } from "@/components/ui/svelte";
	import MetadataField from "@/features/resources/MetadataField.svelte";
	import { resourceGroup, resourceKey, targetMetadata } from "@/features/resources/targetMetadata.svelte";
	import type { RbacInspectionSummary } from "@/lib/types";
	import { cnfast } from "@/lib/utils";
	import { identityLabel, type InspectorIdentity } from "./observedPermissions";
	import type { rbacVerifier } from "./rbacVerifierState.svelte";

	let { model, inspection, kubeconfigSourceKey }: {
		model: ReturnType<typeof rbacVerifier>;
		inspection: RbacInspectionSummary;
		kubeconfigSourceKey?: string;
	} = $props();
	const cluster = $derived(inspection.cluster);
	const metadata = targetMetadata(() => cluster, () => kubeconfigSourceKey);
	const namespaces = $derived.by(() => {
		const names = new Set(metadata.namespaces);
		for (const item of inspection.namespaceAccess) if (item.cluster === cluster) names.add(item.namespace);
		return [...names].sort();
	});
	const resources = $derived([...metadata.resources.keys()].sort());
	const names = $derived.by(() => {
		const plural = model.resource.trim();
		const group = model.apiGroup.trim();
		return metadata.names(model.namespace.trim(), (row) => row.plural === plural && resourceGroup(row) === group);
	});

	function pickResource(key: string) {
		const dot = key.indexOf(".");
		model.resource = dot < 0 ? key : key.slice(0, dot);
		model.apiGroup = dot < 0 ? "" : key.slice(dot + 1);
		if (metadata.resources.get(key) === false) model.namespace = "";
	}
	const activeIdentity = $derived(model.activeIdentity);
	const accessReview = $derived(model.accessReview);
	const identityOptions: Array<[InspectorIdentity["kind"], string]> = [
		["serviceAccount", "ServiceAccount"],
		["user", "User"],
		["group", "Group"],
	];

</script>

<section class={cnfast("rounded-md border bg-card", model.handoffPromoted && "border-amber-500/50 ring-1 ring-amber-500/20")}>
	<div class="border-b border-border px-3 py-2.5">
		<div class="flex items-center gap-2">
			<ShieldCheck class="size-4 text-primary" />
			<p class="text-sm font-semibold">Verify exact action</p>
		</div>
		<p class="mt-1 break-all text-xs text-muted-foreground">Live SubjectAccessReview · {cluster}. Manual only.</p>
	</div>
	<div class="space-y-2.5 p-3">
		{#if !model.manual && activeIdentity.name}
			<div class="rounded-sm border bg-muted/25 p-2">
				<p class="text-[0.625rem] font-semibold uppercase tracking-wide text-muted-foreground">Identity</p>
				<p class="mt-1 break-all text-xs font-medium">{identityLabel(activeIdentity)}</p>
				<Button class="mt-2" size="xs" variant="outline" onclick={() => model.beginIdentity(activeIdentity.kind)}>Change identity</Button>
			</div>
		{:else}
			<div class="flex flex-wrap gap-1">
			{#each identityOptions as identityOption}
				<Button size="xs" variant={model.identityKind === identityOption[0] ? "default" : "outline"} onclick={() => model.beginIdentity(identityOption[0])}>{identityOption[1]}</Button>
				{/each}
			</div>
			<Input bind:value={model.identityName} oninput={model.editManualIdentity} aria-label="Identity name" placeholder={model.identityKind === "group" ? "Group" : "Identity name"} />
			{#if model.identityKind === "serviceAccount"}
				<MetadataField value={model.identityNamespace} options={namespaces} label="ServiceAccount namespace" placeholder="Namespace"
					onChange={(value) => { model.editManualIdentity(); model.identityNamespace = value; }} />
			{:else if model.identityKind === "user"}
				<Input bind:value={model.identityGroups} oninput={model.editManualIdentity} aria-label="Groups" placeholder="Groups, comma-separated" />
			{/if}
		{/if}

		<div class="flex gap-1">
			<Button size="xs" variant={model.targetKind === "resource" ? "default" : "outline"} onclick={() => (model.targetKind = "resource")}>Resource</Button>
			<Button size="xs" variant={model.targetKind === "nonResource" ? "default" : "outline"} onclick={() => (model.targetKind = "nonResource")}>Non-resource</Button>
		</div>
		<div class="grid gap-2 sm:grid-cols-2 lg:grid-cols-1 2xl:grid-cols-2">
			<Input bind:value={model.verb} aria-label="Verb" placeholder="Verb" />
			{#if model.targetKind === "resource"}
				<MetadataField value={model.resource} options={resources} label="Resource" placeholder="Resource"
					selected={resourceKey(model.apiGroup, model.resource)}
					onChange={(value) => (model.resource = value)} onPick={pickResource} />
				<Input bind:value={model.apiGroup} aria-label="API group, blank for core" placeholder="API group (core)" />
				<MetadataField value={model.namespace} options={namespaces} label="Namespace, blank for cluster"
					placeholder="Namespace (cluster if blank)" onChange={(value) => (model.namespace = value)} />
				<Input bind:value={model.subresource} aria-label="Subresource, optional" placeholder="Subresource" />
				<MetadataField value={model.resourceName} options={names} label="Resource name, optional"
					placeholder="Resource name" onChange={(value) => (model.resourceName = value)} />
			{:else}
				<Input bind:value={model.nonResourceUrl} aria-label="Non-resource URL" placeholder="/path" />
			{/if}
		</div>
		<Button
			class="w-full"
			size="sm"
			disabled={model.reviewing || !model.canVerify}
			onclick={model.verify}
		>
			<ShieldCheck data-icon /> {model.reviewing ? "Verifying…" : "Verify access"}
		</Button>
		{#if model.namespaceRequired}
			<p class="text-xs text-amber-700 dark:text-amber-200">{model.manual ? "Enter the ServiceAccount namespace to verify." : "A ServiceAccount namespace is required. Enter it with Change identity."}</p>
		{/if}
		<p class="text-[0.625rem] text-muted-foreground">Result is never inferred from observed grants.</p>
	</div>
</section>

{#if accessReview.kind !== "none"}
	{@const submitted = accessReview.submitted}
	{@const review = accessReview.kind === "done" ? accessReview.result : null}
	<section class="rounded-md border p-3">
		<p class="text-[0.625rem] font-semibold uppercase tracking-wide text-muted-foreground">Latest verification</p>
		{#if review}
			<p class={cnfast("mt-2 text-sm font-semibold capitalize", review.outcome === "allowed" && "text-emerald-600 dark:text-emerald-300", review.outcome === "denied" && "text-destructive", review.outcome === "noOpinion" && "text-amber-600 dark:text-amber-300")}>{review.outcome === "noOpinion" ? "No opinion" : review.outcome}</p>
			{#if review.reason}<p class="mt-1 text-xs text-muted-foreground">{review.reason}</p>{/if}
			{#if review.evaluationError}<p class="mt-1 text-xs text-destructive">{review.evaluationError}</p>{/if}
		{/if}
		{#if accessReview.kind === "failed"}<p class="mt-2 text-xs text-destructive">Verifier unavailable · {accessReview.message}</p>{/if}
		<p class="mt-2 break-words text-[0.625rem] text-muted-foreground">{cluster} · <TimestampText value={submitted.timestamp} precision="second" /><br />{submitted.identity}<br />{submitted.target}</p>
	</section>
{/if}
