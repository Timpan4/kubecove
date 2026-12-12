<script lang="ts">
	import { Save, X } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Button, Input } from "@/components/ui/svelte";
	import MetadataField from "@/features/resources/MetadataField.svelte";
	import { resourceGroup, targetMetadata } from "@/features/resources/targetMetadata.svelte";
	import { type SavedWorkspace, workspaceScopeContexts } from "@/lib/workspace-model";
	import type { SavedPortForwardFormValues } from "./portForwardForms";

	let {
		workspace,
		kubeconfigSourceKey,
		form,
		error,
		editing,
		onValue,
		onCancel,
		onSubmit,
	}: {
		workspace: SavedWorkspace;
		kubeconfigSourceKey?: string;
		form: SavedPortForwardFormValues;
		error: string | null;
		editing: boolean;
		onValue: (key: keyof SavedPortForwardFormValues, value: string) => void;
		onCancel: () => void;
		onSubmit: () => void;
	} = $props();

	const contexts = $derived(workspaceScopeContexts(workspace.scope));
	const metadata = targetMetadata(
		() => contexts.includes(form.clusterContext.trim()) ? form.clusterContext.trim() : "",
		() => kubeconfigSourceKey,
	);
	const services = $derived(form.namespace.trim()
		? metadata.names(form.namespace.trim(), (row) => row.kind === "Service" && !resourceGroup(row))
		: []);

	function inputValue(event: Event): string {
		// SAFETY: this handler is attached only to Input elements in this form.
		return (event.currentTarget as HTMLInputElement).value;
	}
</script>

<div class="rounded-md border bg-muted/20 p-3">
	<div class="grid gap-3 md:grid-cols-3">
		<Input
			value={form.label}
			placeholder="Label"
			aria-label="Saved forward label"
			oninput={(event: Event) => onValue("label", inputValue(event))}
		/>
		<MetadataField
			value={form.clusterContext}
			placeholder="Cluster context"
			label="Saved forward cluster context"
			options={contexts}
			onChange={(value) => onValue("clusterContext", value)}
		/>
		<MetadataField
			value={form.namespace}
			placeholder="Namespace"
			label="Saved forward namespace"
			options={metadata.namespaces}
			onChange={(value) => onValue("namespace", value)}
		/>
		<MetadataField
			value={form.serviceName}
			placeholder="Service name"
			label="Saved forward Service name"
			options={services}
			onChange={(value) => onValue("serviceName", value)}
		/>
		<Input
			value={form.servicePort}
			placeholder="Service port"
			aria-label="Saved forward Service port"
			inputmode="numeric"
			oninput={(event: Event) => onValue("servicePort", inputValue(event))}
		/>
		<Input
			value={form.localPort}
			placeholder="Local port (auto)"
			aria-label="Saved forward local port"
			inputmode="numeric"
			oninput={(event: Event) => onValue("localPort", inputValue(event))}
		/>
	</div>
	{#if error}
		<FriendlyError
			class="mt-3"
			{error}
			context={{ operation: "portForward", fallbackTitle: "Check saved forward" }}
		/>
	{/if}
	<div class="mt-3 flex justify-end gap-2">
		<Button type="button" variant="outline" size="sm" onclick={onCancel}>
			<X data-icon="inline-start" />
			Cancel
		</Button>
		<Button type="button" size="sm" onclick={onSubmit}>
			<Save data-icon="inline-start" />
			{editing ? "Save changes" : "Save forward"}
		</Button>
	</div>
</div>
