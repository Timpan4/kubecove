<script lang="ts">
	import { Save, X } from "lucide-svelte";
	import { Alert, AlertDescription, Button, Input } from "@/components/ui/svelte";
	import MetadataField from "@/features/resources/MetadataField.svelte";
	import { resourceGroup, targetMetadata } from "@/features/resources/targetMetadata.svelte";
	import { type SavedWorkspace, workspaceScopeContexts } from "@/lib/workspace-model";
	import type { SavedForwardFieldError, SavedPortForwardFormValues } from "./portForwardForms";

	let {
		workspace,
		kubeconfigSourceKey,
		form,
		error,
		message,
		portResetMessage,
		editing,
		onValue,
		onCancel,
		onSubmit,
	}: {
		workspace: SavedWorkspace;
		kubeconfigSourceKey?: string;
		form: SavedPortForwardFormValues;
		error: SavedForwardFieldError | null;
		/** Shown at the buttons, because the page is often scrolled down to them. */
		message: string | null;
		portResetMessage?: string;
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

	const errorId = $props.id();
	function validationAttributes(field: keyof SavedPortForwardFormValues) {
		const invalid = error?.field === field;
		const hint = field === "servicePort" || field === "localPort" ? `${errorId}-${field}` : undefined;
		const reset = field === "servicePort" && portResetMessage ? `${errorId}-portReset` : undefined;
		const description = [hint, reset, invalid ? errorId : undefined].filter(Boolean).join(" ");
		return { "aria-invalid": invalid, "aria-describedby": description || undefined };
	}

	function inputValue(event: Event): string {
		// SAFETY: this handler is attached only to Input elements in this form.
		return (event.currentTarget as HTMLInputElement).value;
	}
</script>

{#snippet fieldError(field: keyof SavedPortForwardFormValues)}
	{#if error?.field === field}
		<div id={errorId} role="alert" class="text-xs text-destructive">{error.message}</div>
	{/if}
{/snippet}

<div class="rounded-md border bg-muted/20 p-3">
	<div class="grid gap-3 md:grid-cols-3">
		<div class="min-w-0 space-y-1">
			<div class="text-xs font-medium">Label (optional)</div>
			<Input
				value={form.label}
				placeholder="Label"
				aria-label="Saved forward label"
				oninput={(event: Event) => onValue("label", inputValue(event))}
			/>
		</div>
		<div class="min-w-0 space-y-1">
			<div class="text-xs font-medium">Cluster context</div>
			<MetadataField
				value={form.clusterContext}
				placeholder="Cluster context"
				label="Saved forward cluster context"
				{...validationAttributes("clusterContext")}
				options={contexts}
				onChange={(value) => onValue("clusterContext", value)}
			/>
			{@render fieldError("clusterContext")}
		</div>
		<div class="min-w-0 space-y-1">
			<div class="text-xs font-medium">Namespace</div>
			<MetadataField
				value={form.namespace}
				placeholder="Namespace"
				label="Saved forward namespace"
				{...validationAttributes("namespace")}
				options={metadata.namespaces}
				onChange={(value) => onValue("namespace", value)}
			/>
			{@render fieldError("namespace")}
		</div>
		<div class="min-w-0 space-y-1">
			<div class="text-xs font-medium">Service name</div>
			<MetadataField
				value={form.serviceName}
				placeholder="Service name"
				label="Saved forward Service name"
				{...validationAttributes("serviceName")}
				options={services}
				onChange={(value) => onValue("serviceName", value)}
			/>
			{@render fieldError("serviceName")}
		</div>
		<div class="min-w-0 space-y-1">
			<div id={errorId + "-servicePort"} class="text-xs font-medium">Service port (1–65535)</div>
			<Input
				value={form.servicePort}
				placeholder="Service port"
				aria-label="Saved forward Service port"
				inputmode="numeric"
				{...validationAttributes("servicePort")}
				oninput={(event: Event) => onValue("servicePort", inputValue(event))}
			/>
			{@render fieldError("servicePort")}
			{#if portResetMessage}
				<div id={errorId + "-portReset"} role="status" class="text-xs text-muted-foreground">{portResetMessage}</div>
			{/if}
		</div>
		<div class="min-w-0 space-y-1">
			<div id={errorId + "-localPort"} class="text-xs font-medium">Local port (1024–65535 or blank)</div>
			<Input
				value={form.localPort}
				placeholder="Local port (auto)"
				aria-label="Saved forward local port"
				inputmode="numeric"
				{...validationAttributes("localPort")}
				oninput={(event: Event) => onValue("localPort", inputValue(event))}
			/>
			{@render fieldError("localPort")}
		</div>
	</div>
	{#if message}
		<Alert class="mt-3">
			<AlertDescription>{message}</AlertDescription>
		</Alert>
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
