<script lang="ts">
	import type { AccessRefusal } from "@/lib/account-types";
	import GroupProblems from "./GroupProblems.svelte";
	import IdentityFacts from "./IdentityFacts.svelte";

	let { refusal }: { refusal: AccessRefusal } = $props();
</script>

<!-- What a person needs to ask an admin for access (ADR 0056). -->
<div class="flex min-w-0 flex-col gap-3 text-sm">
	<ul class="flex list-disc flex-col gap-1 pl-4">
		{#each refusal.nextSteps as step (step)}<li>{step}</li>{/each}
	</ul>
	<IdentityFacts user={refusal.user} />
	<GroupProblems user={refusal.user} />
</div>
