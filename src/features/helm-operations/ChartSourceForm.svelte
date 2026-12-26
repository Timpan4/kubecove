<script lang="ts">
	import { Button, Input } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import type { HelmChartSource } from "@/lib/helm-operations-types";
	import { approveHelmChartSource } from "@/lib/tauri-helm-operations";
	import type { TauriClient } from "@/lib/tauri-runtime";

	let { client, onApproved, onCancel }: {
		client: TauriClient;
		onApproved: (source: HelmChartSource) => void;
		onCancel: () => void;
	} = $props();

	const id = $props.id();
	let name = $state("");
	let url = $state("");
	// Write-only. They live in this form alone, and it is gone after the approval.
	let username = $state("");
	let password = $state("");
	let busy = $state(false);
	let error = $state<string | null>(null);

	async function approve(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		busy = true;
		error = null;
		try {
			const source = await approveHelmChartSource(client, {
				name: name.trim(), url: url.trim(), ...(username && { username }), ...(password && { password }),
			});
			username = "";
			password = "";
			onApproved(source);
		} catch (cause) {
			// The password is typed again after a refusal, so it does not stay in the page.
			password = "";
			error = messageFromError(cause);
		} finally {
			busy = false;
		}
	}
</script>

<form role="group" aria-label="Add chart source" class="grid min-w-0 gap-3 rounded-md border bg-background/70 p-3 text-xs sm:grid-cols-2" onsubmit={approve}>
	<label class="grid gap-1 text-muted-foreground">Source name<Input bind:value={name} required autocomplete="off" disabled={busy} /></label>
	<label class="grid gap-1 text-muted-foreground">Source address<Input bind:value={url} required autocomplete="off" spellcheck="false" placeholder="https:// or oci://" aria-describedby={`${id}-scope`} disabled={busy} /></label>
	<label class="grid gap-1 text-muted-foreground">Username (optional)<Input bind:value={username} autocomplete="off" spellcheck="false" disabled={busy} /></label>
	<label class="grid gap-1 text-muted-foreground">Password or token (optional)<Input type="password" bind:value={password} autocomplete="new-password" disabled={busy} /></label>
	<p id={`${id}-scope`} class="text-muted-foreground sm:col-span-2">KubeCove contacts this address only, and only when you load or fetch a chart. It keeps the approval and the credentials in memory until this session ends, and never shows the credentials again.</p>
	{#if error}<p role="alert" class="wrap-anywhere text-destructive sm:col-span-2">{error}</p>{/if}
	<div class="flex flex-wrap justify-end gap-2 sm:col-span-2">
		<Button type="button" variant="outline" size="sm" disabled={busy} onclick={onCancel}>Cancel</Button>
		<Button type="submit" size="sm" disabled={busy || !name.trim() || !url.trim()}>{busy ? "Approving" : "Approve source"}</Button>
	</div>
</form>
