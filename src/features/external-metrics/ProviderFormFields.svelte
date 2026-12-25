<script lang="ts">
	import type { Snippet } from "svelte";
	import { Button, Field, FieldDescription, FieldGroup, FieldLabel, Input, SegmentedControl } from "@/components/ui/svelte";
	import type { ExternalProviderAuth, ExternalProviderKind } from "@/lib/external-metrics-types";
	import { draftEndpointText, type ProviderForm } from "./provider-form";

	let { form = $bindable(), context, urlAllowed, saving, failure, onSave, onCancel }: {
		form: ProviderForm;
		context: string;
		urlAllowed: boolean;
		saving: boolean;
		failure: string | null;
		onSave: () => void;
		onCancel: () => void;
	} = $props();

	const id = $props.id();
	const direct = $derived(form.connection === "url");
	const endpoint = $derived(draftEndpointText(form));
	const plainSecret = $derived(direct && form.auth !== "none" && /^http:/i.test(form.url.trim()));
</script>

{#snippet choice(label: string, control: Snippet)}
	<div class="flex flex-wrap items-center justify-between gap-2"><span class="font-medium" aria-hidden="true">{label}</span>{@render control()}</div>
{/snippet}

{#snippet kind()}
	<SegmentedControl value={form.kind} options={[{ value: "prometheus", label: "Prometheus" }, { value: "openCost", label: "OpenCost" }]} onChange={(value: ExternalProviderKind) => (form.kind = value)} ariaLabel="Type" />
{/snippet}
{#snippet connection()}
	<SegmentedControl
		value={form.connection}
		options={[{ value: "serviceProxy", label: "Kubernetes Service" }, ...(urlAllowed ? [{ value: "url" as const, label: "URL" }] : [])]}
		onChange={(value: ProviderForm["connection"]) => { form.connection = value; form.secret = ""; }}
		ariaLabel="Connection"
	/>
{/snippet}
{#snippet signIn()}
	<SegmentedControl
		value={form.auth}
		options={[{ value: "none", label: "None" }, { value: "bearerToken", label: "Token" }, { value: "basic", label: "Password" }]}
		onChange={(value: ExternalProviderAuth) => { form.auth = value; form.secret = ""; }}
		ariaLabel="Sign-in"
	/>
{/snippet}
{#snippet scheme()}
	<SegmentedControl value={form.scheme} options={[{ value: "http", label: "http" }, { value: "https", label: "https" }]} onChange={(value: ProviderForm["scheme"]) => (form.scheme = value)} ariaLabel="Scheme" />
{/snippet}

<form class="rounded-md border p-3 text-xs" aria-label="Add provider" onsubmit={(event) => { event.preventDefault(); onSave(); }}>
	<FieldGroup class="gap-3">
		{@render choice("Type", kind)}
		<Field><FieldLabel for={`${id}-name`}>Name</FieldLabel><Input id={`${id}-name`} bind:value={form.name} autocomplete="off" /></Field>
		{@render choice("Connection", connection)}
		{#if direct}
			<Field><FieldLabel for={`${id}-url`}>URL</FieldLabel><Input id={`${id}-url`} bind:value={form.url} inputmode="url" autocomplete="off" placeholder="https://prometheus.example.com" /></Field>
			{@render choice("Sign-in", signIn)}
			{#if form.auth === "basic"}
				<Field><FieldLabel for={`${id}-user`}>Username</FieldLabel><Input id={`${id}-user`} bind:value={form.username} autocomplete="off" /></Field>
			{/if}
			{#if form.auth !== "none"}
				<Field>
					<FieldLabel for={`${id}-secret`}>{form.auth === "basic" ? "Password" : "Token"}</FieldLabel>
					<Input id={`${id}-secret`} type="password" bind:value={form.secret} autocomplete="new-password" />
					<FieldDescription>Sent once and never shown again.{plainSecret ? " Use https. Only this machine can receive it over http." : ""}</FieldDescription>
				</Field>
			{/if}
		{:else}
			<div class="grid gap-3 sm:grid-cols-[1fr_1fr_5rem]">
				<Field><FieldLabel for={`${id}-ns`}>Namespace</FieldLabel><Input id={`${id}-ns`} bind:value={form.namespace} autocomplete="off" /></Field>
				<Field><FieldLabel for={`${id}-service`}>Service</FieldLabel><Input id={`${id}-service`} bind:value={form.service} autocomplete="off" /></Field>
				<Field><FieldLabel for={`${id}-port`}>Port</FieldLabel><Input id={`${id}-port`} bind:value={form.port} inputmode="numeric" autocomplete="off" /></Field>
			</div>
			{@render choice("Scheme", scheme)}
			<Field>
				<FieldLabel for={`${id}-prefix`}>Path prefix</FieldLabel><Input id={`${id}-prefix`} bind:value={form.pathPrefix} autocomplete="off" placeholder="/prometheus" />
				<FieldDescription>Reached through the Kubernetes API with your own access. It needs get on services/proxy.</FieldDescription>
			</Field>
		{/if}
		<Field>
			<FieldLabel for={`${id}-labels`}>Cluster labels</FieldLabel><Input id={`${id}-labels`} bind:value={form.labels} autocomplete="off" placeholder="cluster=dev, region=eu" />
			<FieldDescription>Only for a provider that holds several clusters.</FieldDescription>
		</Field>
		<p class="[overflow-wrap:anywhere]">Saves for {context}: {endpoint ?? "no complete address yet"}</p>
		{#if failure}<p role="alert" class="text-destructive [overflow-wrap:anywhere]">{failure}</p>{/if}
		<div class="flex justify-end gap-2">
			<Button type="button" variant="ghost" size="sm" onclick={onCancel}>Cancel</Button>
			<Button type="submit" size="sm" disabled={saving}>Save provider</Button>
		</div>
	</FieldGroup>
</form>
