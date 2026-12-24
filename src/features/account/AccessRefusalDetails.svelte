<script lang="ts">
	import { GROUPS_OVERAGE, ignoredGroupText } from "@/lib/account-text";
	import type { AccessRefusal } from "@/lib/account-types";
	import IdentityFacts from "./IdentityFacts.svelte";

	let { refusal }: { refusal: AccessRefusal } = $props();
</script>

<!-- What a person needs to ask an admin for access (ADR 0056). -->
<div class="flex min-w-0 flex-col gap-3 text-sm">
	<ul class="flex list-disc flex-col gap-1 pl-4">
		{#each refusal.nextSteps as step (step)}<li>{step}</li>{/each}
	</ul>
	<IdentityFacts user={refusal.user} />
	{#if refusal.user.groupsOverage || refusal.user.ignoredGroups.length > 0}
		<div class="flex flex-col gap-1">
			<p class="font-medium">Ignored groups</p>
			{#if refusal.user.groupsOverage}<p class="text-muted-foreground">{GROUPS_OVERAGE}</p>{/if}
			{#each refusal.user.ignoredGroups as group, index (index)}
				<p class="break-words text-muted-foreground">{ignoredGroupText(group)}</p>
			{/each}
		</div>
	{/if}
</div>
