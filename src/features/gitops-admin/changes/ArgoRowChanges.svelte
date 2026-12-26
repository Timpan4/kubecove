<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { ArgoAdminInstance, GitOpsAdminChange } from "@/lib/gitops-admin-types";
	import type { AdminRow } from "../admin-rows";
	import { type ChangeForm, type ChangeSection, rowChanges } from "./argo-changes";

	let {
		instance,
		section,
		row,
		onOpenForm,
		onReview,
	}: {
		instance: ArgoAdminInstance;
		section: ChangeSection;
		row: AdminRow;
		onOpenForm: (form: ChangeForm) => void;
		onReview: (change: GitOpsAdminChange) => void;
	} = $props();

	const changes = $derived(rowChanges(instance, section, row.name, row.object));
</script>

{#each changes as { label, form, change } (label)}
	<Button type="button" variant="ghost" size="sm" aria-label={label} onclick={() => {
		if (form) onOpenForm(form);
		else if (change) onReview(change);
	}}>{form ? (form.kind === "editProject" ? "Edit" : "Rotate credential") : "Remove"}</Button>
{/each}
