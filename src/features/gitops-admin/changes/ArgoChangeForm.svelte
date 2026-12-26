<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { onMount, untrack } from "svelte";
	import { Button, Field, FieldDescription, FieldLabel, Input, SegmentedControl, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue, Textarea } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import type { GitOpsAdminChange } from "@/lib/gitops-admin-types";
	import { queryKeys } from "@/lib/queryKeys";
	import { listResourceScope } from "@/lib/tauri";
	import { ARGO_SECTIONS, objectName } from "../admin-rows";
	import { buildChange, type ChangeForm, credentialSecrets, initialInput, NO_CREDENTIAL } from "./argo-changes";

	let {
		client,
		context,
		kubeconfigEnvVar,
		namespace,
		form,
		onReview,
		onCancel,
	}: AreaConnection & {
		/** The namespace of the Argo CD instance. */
		namespace: string;
		form: ChangeForm;
		onReview: (change: GitOpsAdminChange) => void;
		onCancel: () => void;
	} = $props();

	const id = $props.id();
	const input = $state(untrack(() => initialInput(form)));
	let error = $state<string | null>(null);
	let element: HTMLFormElement;
	// The button that opened the form can be far from it.
	onMount(() => element.querySelector<HTMLElement>("input, textarea, [data-slot=select-trigger]")?.focus());

	const isProject = $derived(form.kind === "createProject" || form.kind === "editProject");
	const secretsRead = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.gitOpsCredentialSecrets(context, namespace, kubeconfigEnvVar),
			label: "gitops.admin.secrets",
			read: async (request) => {
				const { resources, failures } = await listResourceScope(client, context, [{ kind: "Secret", namespace }], kubeconfigEnvVar, request);
				const [failure] = failures;
				if (failure) throw failure.error;
				return resources;
			},
		}),
		enabled: !isProject,
		retry: false,
		staleTime: 0,
	}));
	const secrets = $derived(credentialSecrets(secretsRead.data ?? [], namespace, form.target));
	const optional = $derived(form.kind === "registerRepository");
	const options = $derived([...(optional ? [{ value: NO_CREDENTIAL, label: "No credential" }] : []), ...secrets.map(({ name, uid }) => ({ value: uid, label: name }))]);
	const placeholder = $derived(secretsRead.isPending ? "Reading Secrets" : secrets.length ? "Choose a Secret" : `No Secret found in ${namespace}`);

	const secretKeys = $derived(form.section === ARGO_SECTIONS.destinations
		? "It needs the key config with an Argo CD cluster configuration."
		: "It needs the keys that Argo CD reads, such as username and password, or sshPrivateKey.");

	const TYPES = [{ value: "git", label: "Git" }, { value: "helm", label: "Helm" }, { value: "oci", label: "OCI" }] as const;
	const ORPHANS = [{ value: "off", label: "Off" }, { value: "on", label: "On" }, { value: "warn", label: "On with warnings" }] as const;

	// A refusal is about the input it was given for.
	$effect(() => {
		$state.snapshot(input);
		error = null;
	});

	function submit(event: SubmitEvent) {
		event.preventDefault();
		const result = buildChange(form, input, secrets);
		error = "error" in result ? result.error : null;
		if ("change" in result) onReview(result.change);
	}
</script>

<form bind:this={element} aria-label={form.title} class="flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3" onsubmit={submit} novalidate>
	<h5 class="font-medium">{form.title}</h5>
	{#if form.managedBy}
		<p class="wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-2">{objectName(form.managedBy)} manages this Secret, so KubeCove does not change it here. Change its source instead.</p>
	{/if}
	<div class="grid min-w-0 gap-3 @min-[40rem]:grid-cols-2">
		{#if !form.target}
			<Field>
				<FieldLabel for={`${id}-name`}>Name</FieldLabel>
				<Input id={`${id}-name`} autocomplete="off" spellcheck={false} bind:value={input.name} />
			</Field>
		{/if}
		{#if form.kind === "registerRepository"}
			<Field>
				<FieldLabel for={`${id}-url`}>URL</FieldLabel>
				<Input id={`${id}-url`} autocomplete="off" spellcheck={false} bind:value={input.url} />
			</Field>
			<Field>
				<span class="text-xs/relaxed font-medium">Type</span>
				<div><SegmentedControl ariaLabel="Type" value={input.repositoryType} options={[...TYPES]} onChange={(value) => (input.repositoryType = value)} /></div>
			</Field>
		{:else if form.kind === "registerDestination"}
			<Field>
				<FieldLabel for={`${id}-server`}>API server URL</FieldLabel>
				<Input id={`${id}-server`} autocomplete="off" spellcheck={false} bind:value={input.server} />
			</Field>
		{/if}
		{#if isProject}
			<Field>
				<FieldLabel for={`${id}-description`}>Description</FieldLabel>
				<Input id={`${id}-description`} autocomplete="off" bind:value={input.description} />
			</Field>
			<Field>
				<FieldLabel for={`${id}-repos`}>Source repositories</FieldLabel>
				<Textarea id={`${id}-repos`} class="max-h-48 font-mono" spellcheck={false} aria-describedby={`${id}-repos-help`} bind:value={input.sourceRepos} />
				<FieldDescription id={`${id}-repos-help`}>One URL or pattern per line. None allows no repository.</FieldDescription>
			</Field>
			<Field>
				<FieldLabel for={`${id}-destinations`}>Destinations</FieldLabel>
				<Textarea id={`${id}-destinations`} class="max-h-48 font-mono" spellcheck={false} aria-describedby={`${id}-destinations-help`} bind:value={input.destinations} />
				<FieldDescription id={`${id}-destinations-help`}>One per line: cluster URL or name, a space, then the namespace.</FieldDescription>
			</Field>
			<Field>
				<span class="text-xs/relaxed font-medium">Orphan monitoring</span>
				<div><SegmentedControl ariaLabel="Orphan monitoring" value={input.orphans} options={[...ORPHANS]} onChange={(value) => (input.orphans = value)} /></div>
			</Field>
		{:else}
			<Field>
				<span class="text-xs/relaxed font-medium" aria-hidden="true">Credential Secret</span>
				<Select value={input.credential || undefined} items={options} onValueChange={(value: string) => (input.credential = value)}>
					<SelectTrigger class="w-full" ariaLabel="Credential Secret" aria-describedby={`${id}-secret-help`}><SelectValue {placeholder} /></SelectTrigger>
					<SelectContent>
						<SelectGroup>
							{#each options as { value, label } (value)}<SelectItem {value} {label}>{label}</SelectItem>{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
				<FieldDescription id={`${id}-secret-help`}>KubeCove never asks for a credential. It reads this Secret when you confirm, and never shows its values. {secretKeys}</FieldDescription>
			</Field>
		{/if}
	</div>
	{#if form.kind === "editProject"}
		<p class="text-muted-foreground">Roles, sync windows and signature keys stay as they are.</p>
	{/if}
	{#if secretsRead.isError}
		<div role="alert" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-2 text-destructive">
			<span class="min-w-0 wrap-anywhere">The Secrets in {namespace} could not be read. {messageFromError(secretsRead.error)}</span>
			<Button type="button" variant="outline" size="sm" disabled={secretsRead.isFetching} onclick={() => void secretsRead.refetch()}>Retry</Button>
		</div>
	{/if}
	{#if error}<p role="alert" class="wrap-anywhere text-destructive">{error}</p>{/if}
	<div class="flex flex-wrap gap-2">
		<Button type="submit" size="sm">Review change</Button>
		<Button type="button" size="sm" variant="outline" onclick={onCancel}>Cancel</Button>
	</div>
</form>
