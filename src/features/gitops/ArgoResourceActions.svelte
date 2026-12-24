<script lang="ts">
	import { Button, Field, FieldLabel, Input, Spinner } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import type { ArgoResourceAction } from "@/lib/types";

	let { actions, error, transport, disabled, onReview }: {
		/** Undefined until Argo CD answered for the selected resource. */
		actions: ArgoResourceAction[] | undefined;
		error: unknown;
		transport: "connected" | "kubernetes";
		disabled: boolean;
		onReview: (action: string, parameters: Record<string, string>) => void;
	} = $props();
	let entered = $state<Record<string, string>>({});
	const uid = $props.id();
	const keyOf = (action: string, parameter: string) => JSON.stringify([action, parameter]);

	function review(action: ArgoResourceAction) {
		const parameters = Object.fromEntries((action.params ?? []).flatMap(({ name, default: initial = "" }) => {
			const value = entered[keyOf(action.name, name)] ?? initial;
			return value ? [[name, value]] : [];
		}));
		onReview(action.name, parameters);
	}
</script>

<section aria-label="Resource actions" class="min-w-0 rounded-lg border bg-surface-1 p-3 text-xs">
	<h3 class="font-semibold uppercase tracking-wide text-muted-foreground">Resource actions</h3>
	{#if transport !== "connected"}
		<p class="mt-1.5 text-muted-foreground">Resource actions need a connected Argo CD profile. The Kubernetes API does not report them.</p>
	{:else if actions?.length}
		<div class="mt-2 space-y-2">
			{#each actions as action (action.name)}
				{@const label = action.displayName || action.name}
				<div role="group" aria-label={label} class="flex flex-wrap items-end gap-2">
					{#each action.params ?? [] as parameter, index (parameter.name)}
						{@const key = keyOf(action.name, parameter.name)}
						{@const id = `${uid}-${action.name}-${index}`}
						<Field class="w-40"><FieldLabel for={id}>{parameter.name}</FieldLabel><Input {id} value={entered[key] ?? parameter.default ?? ""} disabled={action.disabled} oninput={(event: Event) => { entered[key] = (event.currentTarget as HTMLInputElement).value; }} /></Field>
					{/each}
					<Button type="button" size="sm" variant="outline" disabled={disabled || action.disabled} onclick={() => review(action)}>Review {label}</Button>
					{#if action.disabled}<span class="self-center text-muted-foreground">Argo CD reports this action as disabled for the resource's current state.</span>{/if}
				</div>
			{/each}
		</div>
	{:else if actions}
		<p class="mt-1.5 text-muted-foreground">Argo CD reports no actions for this resource.</p>
	{:else if error}
		<p class="mt-1.5 break-words text-destructive">Resource actions could not be read. {messageFromError(error)}</p>
	{:else}
		<div class="mt-1.5 flex items-center gap-2 text-muted-foreground" role="status"><Spinner class="size-3.5" /> Loading resource actions</div>
	{/if}
</section>
