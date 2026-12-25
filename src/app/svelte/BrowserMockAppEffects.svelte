<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import { onMount } from "svelte";
	import { startAccountWorkspaces, stopAccountWorkspaces } from "@/features/workspaces/accountWorkspaces";
	import { isRemoteLive } from "@/lib/remote-notice";
	import { desktopRemoteConnection } from "@/lib/remote-runtime";
	import { isAppUpdatesEnabled } from "@/lib/release-channel";
	import { scheduleAutomaticUpdateCheck } from "./appUpdateStore";

	const queryClient = useQueryClient();
	let remoteScopeInitialized = false;
	let lastRemoteScope: string | null = null;

	onMount(() => {
		if (!isAppUpdatesEnabled()) return;
		return scheduleAutomaticUpdateCheck();
	});

	const remoteLive = $derived($desktopRemoteConnection !== null && isRemoteLive($desktopRemoteConnection));
	$effect(() => {
		if (!remoteLive) return;
		void startAccountWorkspaces();
		return stopAccountWorkspaces;
	});

	$effect(() => {
		const remoteScope = $desktopRemoteConnection?.serverUrl ?? null;
		if (!remoteScopeInitialized) {
			remoteScopeInitialized = true;
			lastRemoteScope = remoteScope;
			return;
		}
		if (lastRemoteScope === remoteScope) return;
		lastRemoteScope = remoteScope;
		void queryClient.resetQueries();
	});

</script>
