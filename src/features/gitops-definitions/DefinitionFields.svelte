<script lang="ts">
	import { Checkbox, Input, SegmentedControl } from "@/components/ui/svelte";
	import type { DefinitionIssue } from "@/lib/gitops-definitions-types";
	import { fieldIssues, type FormField, localFieldError, readForm, writeField } from "./definition-form";

	let { content, previewed, issues, onEdit }: {
		content: string;
		/** The text that `issues` are about. */
		previewed?: string;
		issues: readonly DefinitionIssue[];
		onEdit: (content: string) => void;
	} = $props();

	const uid = $props.id();
	const form = $derived(readForm(content));
	const found = $derived(fieldIssues(content, previewed, issues));
	/** A template starts empty, so its fields are not errors before the user has been there. */
	let touched = $state.raw<ReadonlySet<string>>(new Set());

	function write(field: FormField, value: string | boolean) {
		touched = new Set(touched).add(field.id);
		onEdit(writeField(content, field, value));
	}
	function problem(field: FormField): { message: string; error: boolean } | null {
		const local = touched.has(field.id) ? localFieldError(field) : null;
		if (local) return { message: local, error: true };
		const issue = found.get(field.id);
		return issue ? { message: issue.message, error: issue.severity === "error" } : null;
	}
</script>

{#if form.state === "unavailable"}
	<p class="rounded-md border bg-background/50 p-3 text-xs text-muted-foreground">{form.reason}</p>
{:else}
	<div class="flex min-w-0 flex-col gap-4">
		{#each form.groups as { title, fields } (title)}
			{#if fields.length}
				<fieldset class="min-w-0">
					<legend class="mb-2 text-xs font-semibold">{title}</legend>
					<div class="grid min-w-0 gap-3 sm:grid-cols-2">
						{#each fields as field (field.id)}
							{@const issue = problem(field)}
							{@const id = `${uid}-${field.id}`}
							<div class={["flex min-w-0 flex-col gap-1 text-xs", field.type === "select" && "col-span-full overflow-x-auto"]}>
								{#if field.type === "check" || field.type === "present"}
									<div class="flex min-h-7 items-center gap-2">
										<Checkbox {id} checked={field.checked} aria-describedby={issue ? `${id}-issue` : undefined} onCheckedChange={(checked) => write(field, checked)} />
										<label for={id} class="cursor-pointer">{field.label}</label>
									</div>
								{:else if field.type === "select"}
									<span class="text-muted-foreground">{field.label}</span>
									<SegmentedControl class="self-start" value={field.value} options={(field.options ?? []).map((value) => ({ value, label: value }))} onChange={(value: string) => write(field, value)} ariaLabel={field.label} />
								{:else}
									<label for={id} class="text-muted-foreground">{field.label}</label>
									<Input {id} value={field.value} autocomplete="off" spellcheck="false" aria-required={field.required} aria-invalid={issue?.error ? true : undefined} aria-describedby={issue ? `${id}-issue` : undefined}
										oninput={(event: Event & { currentTarget: HTMLInputElement }) => write(field, event.currentTarget.value)} />
								{/if}
								{#if issue}<p id={`${id}-issue`} class={["wrap-anywhere", issue.error ? "text-destructive" : "text-amber-700 dark:text-amber-300"]}>{issue.message}</p>{/if}
							</div>
						{/each}
					</div>
				</fieldset>
			{/if}
		{/each}
		{#if form.note}<p class="text-xs text-muted-foreground">{form.note}</p>{/if}
	</div>
{/if}
