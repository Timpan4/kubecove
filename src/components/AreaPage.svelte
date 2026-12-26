<script lang="ts">
	import { ArrowLeft } from "lucide-svelte";
	import { type ComponentType, onMount, type Snippet, type SvelteComponent } from "svelte";
	import { Badge, Button } from "@/components/ui/svelte";

	let {
		icon: Icon,
		title,
		context,
		backLabel,
		onBack,
		actions,
		children,
	}: {
		icon: ComponentType<SvelteComponent>;
		title: string;
		/** The context the page reads, or how many it covers. */
		context: string;
		backLabel?: string;
		onBack?: () => void;
		actions?: Snippet;
		children: Snippet;
	} = $props();

	let heading: HTMLHeadingElement;
	onMount(() => {
		// A button on the page before this one is gone, and took the keyboard position with it.
		if (!document.activeElement || document.activeElement === document.body) heading.focus({ preventScroll: true });
	});
</script>

<section aria-label={title} class="flex w-full flex-col gap-4 px-3 py-4 md:px-5 md:py-5">
	<header class="flex flex-wrap items-center gap-3">
		<Icon class="size-5 text-muted-foreground" />
		<h2 bind:this={heading} tabindex="-1" class="rounded-sm font-heading text-lg font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">{title}</h2>
		<Badge variant="outline" class="max-w-60 truncate" title={context}><span class="sr-only">{"Context: "}</span>{context}</Badge>
		{@render actions?.()}
		{#if onBack && backLabel}
			<Button type="button" variant="ghost" size="sm" onclick={onBack}>
				<ArrowLeft data-icon="inline-start" />{backLabel}
			</Button>
		{/if}
	</header>
	{@render children()}
</section>
