<script lang="ts">
	import { GROUPS_OVERAGE, ignoredGroupText } from "@/lib/account-text";
	import type { SignedInUser } from "@/lib/account-types";

	let { user }: { user: Pick<SignedInUser, "groupsOverage" | "ignoredGroups"> } = $props();
</script>

{#if user.groupsOverage}
	<div class="flex flex-col gap-1">
		<h3 class="font-medium">Missing groups</h3>
		<p class="text-muted-foreground">{GROUPS_OVERAGE}</p>
	</div>
{/if}
{#if user.ignoredGroups.length > 0}
	<div class="flex flex-col gap-1">
		<h3 class="font-medium">Ignored groups</h3>
		{#each user.ignoredGroups as group, index (index)}
			<p class="break-words text-muted-foreground">{ignoredGroupText(group)}</p>
		{/each}
	</div>
{/if}
