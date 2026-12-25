<script lang="ts">
	import { Field, FieldDescription, FieldGroup, FieldLabel, Input, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/svelte";
	import type { DebugContainerState } from "@/lib/debug-containers-types";
	import { type DebugDraft, PROFILES, SHELLS, shellPath, shellsOf, withImage } from "./debug-containers-model";

	interface Option {
		value: string;
		label: string;
		hint?: string;
	}

	// A Select shows an empty value as no choice, and neither an image nor a container can have this name.
	const NONE = ":none";

	let { options, draft, disabled, onChange }: {
		options: DebugContainerState;
		draft: DebugDraft;
		disabled: boolean;
		onChange: (draft: DebugDraft) => void;
	} = $props();

	const id = $props.id();
	const images = $derived<Option[]>([
		...options.images.map(({ reference, purpose }) => ({ value: reference, label: reference, hint: purpose })),
		{ value: NONE, label: "Other image…" },
	]);
	const targets = $derived<Option[]>([
		{ value: NONE, label: "None" },
		...options.targetContainers.map(({ name, running }) => ({ value: name, label: running ? name : `${name} (not running)` })),
	]);
	const shells = $derived<Option[]>(shellsOf(options, draft.image).map((shell) => ({ value: shell, label: shellPath(shell) })));
	const targetHint = $derived.by(() => {
		if (options.hostProcesses) return "This Pod uses the processes of its Node, so the shell sees every process on the Node.";
		if (options.sharesProcessNamespace) return "The containers of this Pod already share their processes.";
		return draft.targetContainer ? "The shell sees this container's processes." : "The shell sees only its own processes.";
	});
</script>

{#snippet choice(name: string, value: string, items: Option[], hint: string | undefined, pick: (value: string) => void)}
	<Field>
		<FieldLabel for={`${id}-${name}`}>{name}</FieldLabel>
		<Select value={value || NONE} {items} {disabled} onValueChange={(picked: string) => pick(picked === NONE ? "" : picked)}>
			<SelectTrigger id={`${id}-${name}`} aria-label={name} class="w-full min-w-0"><SelectValue class="truncate" /></SelectTrigger>
			<!-- The list is outside the dialog, so it needs the layer of the dialog to show above it. -->
			<SelectContent class="z-dialog!">
				<SelectGroup>
					{#each items as item (item.value)}
						<SelectItem value={item.value} label={item.label}>
							<span class="flex flex-col">
								<span data-option>{item.label}</span>
								{#if item.hint}<span class="text-muted-foreground">{item.hint}</span>{/if}
							</span>
						</SelectItem>
					{/each}
				</SelectGroup>
			</SelectContent>
		</Select>
		{#if hint}<FieldDescription>{hint}</FieldDescription>{/if}
	</Field>
{/snippet}

<FieldGroup>
	{@render choice("Image", draft.image, images, options.images.find(({ reference }) => reference === draft.image)?.purpose, (image) => onChange(withImage(draft, options, image)))}
	{#if !draft.image}
		<Field>
			<FieldLabel for={`${id}-reference`}>Image reference</FieldLabel>
			<Input
				id={`${id}-reference`}
				class="font-mono"
				placeholder="registry.example.com/tools/debug:1.0"
				autocomplete="off"
				spellcheck={false}
				{disabled}
				value={draft.customImage}
				oninput={(event: Event & { currentTarget: HTMLInputElement }) => onChange({ ...draft, customImage: event.currentTarget.value })}
			/>
			<FieldDescription>The Node pulls this image. Use one that you trust.</FieldDescription>
		</Field>
	{/if}
	{@render choice("Target container", draft.targetContainer, targets, targetHint, (targetContainer) => onChange({ ...draft, targetContainer }))}
	{@render choice("Shell", draft.shell, shells, undefined, (picked) => onChange({ ...draft, shell: SHELLS.find((shell) => shell === picked) ?? draft.shell }))}
	{@render choice("Security profile", draft.profile, PROFILES, PROFILES.find(({ value }) => value === draft.profile)?.description, (picked) => onChange({ ...draft, profile: PROFILES.find(({ value }) => value === picked)?.value ?? draft.profile }))}
</FieldGroup>
