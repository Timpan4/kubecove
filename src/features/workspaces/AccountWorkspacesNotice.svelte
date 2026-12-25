<script lang="ts">
	import { Alert, AlertDescription, AlertTitle, Button } from "@/components/ui/svelte";
	import {
		accountWorkspaces,
		browserOnlyWorkspaces,
		copyBrowserWorkspacesToAccount,
		saveAccountWorkspacesNow,
		startAccountWorkspaces,
	} from "./accountWorkspaces";
	import { workspaceStore } from "./workspaceStore";

	const { workspaces } = workspaceStore;
	const browserOnly = $derived($accountWorkspaces.place === "account" ? browserOnlyWorkspaces($workspaces).length : 0);
</script>

{#if $accountWorkspaces.loadError}
	<Alert>
		<AlertTitle>Your saved workspaces could not be loaded</AlertTitle>
		<AlertDescription>
			<p>{$accountWorkspaces.loadError}</p>
			<p>Until they load, changes are saved only in this browser.</p>
			<Button type="button" variant="outline" size="sm" class="mt-2" onclick={() => startAccountWorkspaces()}>Load again</Button>
		</AlertDescription>
	</Alert>
{:else if $accountWorkspaces.place === "account"}
	<div class="flex flex-col gap-2">
		<p class="text-xs text-muted-foreground">Workspaces are saved to your account on this server.</p>
		{#if $accountWorkspaces.unsaved}
			<Alert>
				<AlertTitle>Workspace changes are not saved yet</AlertTitle>
				<AlertDescription>
					<p>{$accountWorkspaces.unsaved}</p>
					<Button type="button" variant="outline" size="sm" class="mt-2" onclick={() => saveAccountWorkspacesNow()}>Save again</Button>
				</AlertDescription>
			</Alert>
		{/if}
		{#if browserOnly > 0}
			<div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
				<span>{browserOnly === 1 ? "1 workspace is" : `${browserOnly} workspaces are`} saved only in this browser.</span>
				<Button type="button" variant="outline" size="sm" onclick={copyBrowserWorkspacesToAccount}>Copy to my account</Button>
			</div>
		{/if}
	</div>
{/if}
