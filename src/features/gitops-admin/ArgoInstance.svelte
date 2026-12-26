<script lang="ts">
	import { untrack } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import type { ArgoAdminInstance, GitOpsAdminChange } from "@/lib/gitops-admin-types";
	import { argoSections } from "./admin-rows";
	import AdminSectionList from "./AdminSectionList.svelte";
	import ArgoChangeForm from "./changes/ArgoChangeForm.svelte";
	import ArgoRowChanges from "./changes/ArgoRowChanges.svelte";
	import { type ChangeForm, isChangeSection, sectionForm } from "./changes/argo-changes";

	let {
		instance,
		runs,
		onReview,
		...connection
	}: AreaConnection & {
		instance: ArgoAdminInstance;
		runs: number;
		onReview?: (change: GitOpsAdminChange) => void;
	} = $props();

	let form = $state.raw<ChangeForm | null>(null);
	let opener: HTMLElement | null = null;
	function openForm(next: ChangeForm) {
		opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
		form = next;
	}
	function closeForm() {
		form = null;
		if (opener?.isConnected) opener.focus();
	}
	let seenRuns = untrack(() => runs);
	$effect(() => {
		if (runs !== seenRuns) form = null;
		seenRuns = runs;
	});

	// A section that offers a registration shows without rows too.
	const sections = $derived(argoSections(instance).filter(({ name, rows }) => rows.length > 0 || (onReview && isChangeSection(name))));
</script>

<div class="flex min-w-0 flex-col gap-3">
	<p class="font-medium">{[instance.namespace, instance.instance === instance.namespace ? undefined : instance.instance, instance.version ?? "Version unknown"].filter(Boolean).join(" · ")}</p>
	{#each sections as section (section.name)}
		{@const { name } = section}
		{#if onReview && isChangeSection(name)}
			{@const registration = sectionForm(name)}
			<AdminSectionList {section}>
				{#snippet actions()}<Button type="button" variant="outline" size="sm" onclick={() => openForm(registration)}>{registration.title}</Button>{/snippet}
				{#snippet editor()}
					{#if form?.section === name}
						{#key form}<ArgoChangeForm {...connection} namespace={instance.namespace} {form} {onReview} onCancel={closeForm} />{/key}
					{/if}
				{/snippet}
				{#snippet rowActions(row)}<ArgoRowChanges {instance} section={name} {row} onOpenForm={openForm} {onReview} />{/snippet}
			</AdminSectionList>
		{:else}
			<AdminSectionList {section} />
		{/if}
	{/each}
</div>
