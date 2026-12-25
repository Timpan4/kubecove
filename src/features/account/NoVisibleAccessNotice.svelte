<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import { NO_VISIBLE_ACCESS, NO_VISIBLE_ACCESS_TITLE } from "@/lib/account-text";
	import { USE_BROWSER_DEV_MOCKS } from "@/lib/build-env";
	import { desktopRemoteConnection } from "@/lib/remote-runtime";
	import { AccountRead } from "./account.svelte";

	/** Settings shows its own copy on the Account page. */
	let { hidden }: { hidden: boolean } = $props();
	const read = new AccountRead();
	let dismissed = $state(false);
	// The browser always has a server session. The desktop has one while its remote is connected.
	const signedIn = $derived(!USE_BROWSER_DEV_MOCKS || $desktopRemoteConnection?.connected === true);
	const shown = $derived(signedIn && !hidden && !dismissed && read.account?.hasVisibleAccess === false);

	$effect(() => {
		if (!signedIn) return;
		dismissed = false;
		void read.load();
	});
</script>

{#if shown}
	<div role="status" aria-label={NO_VISIBLE_ACCESS_TITLE} class="flex items-start justify-between gap-3 border-b bg-amber-500/10 px-4 py-3 text-sm text-amber-700 dark:text-amber-200">
		<div class="flex min-w-0 flex-col gap-1">
			<p class="font-medium">{NO_VISIBLE_ACCESS_TITLE}</p>
			<p>{NO_VISIBLE_ACCESS}</p>
		</div>
		<Button type="button" size="sm" variant="outline" onclick={() => (dismissed = true)}>Dismiss</Button>
	</div>
{/if}
