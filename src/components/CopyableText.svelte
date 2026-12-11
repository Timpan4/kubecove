<script lang="ts">
	import { tick } from "svelte";
	import { Check, Copy } from "lucide-svelte";
	import { copyTextWithAnnouncement } from "./copy-text";
	import { copyToast } from "./CopyToast.svelte";
	import Tooltip from "./ui/svelte/Tooltip.svelte";
	import TooltipContent from "./ui/svelte/TooltipContent.svelte";
	import TooltipTrigger from "./ui/svelte/TooltipTrigger.svelte";

	let {
		value,
		label,
		class: className = "",
		textClass = "",
		onActivate,
		actionLabel,
		keepSuffix = 0,
		active,
	}: {
		value: string;
		label: string;
		class?: string;
		textClass?: string;
		onActivate?: () => void;
		actionLabel?: string;
		/** Keep this many trailing characters visible when the action label overflows. */
		keepSuffix?: number;
		active?: boolean;
	} = $props();

	let copied = $state(false);
	let message = $state("");
	const triggerId = $props.id();
	const copyButtonClass = "inline-flex size-5 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50";
	let tooltipReady = $state(false);
	async function activateTooltip(focused: boolean) {
		tooltipReady = true;
		await tick();
		if (focused) document.getElementById(triggerId)?.focus({ preventScroll: true });
	}

	async function handleCopy(event: MouseEvent) {
		event.stopPropagation();
		const result = await copyTextWithAnnouncement(
			(nextMessage) => (message = nextMessage),
			navigator.clipboard,
			value,
			label,
		);
		copied = result.startsWith("Copied ");
		copyToast.set(copied ? `Copied ${label}: ${value}` : result);
	}
</script>

<span class={`flex min-w-0 items-center gap-1 ${className}`}>
	{#if onActivate}
		<button
			type="button"
			class={`min-w-0 cursor-pointer truncate rounded-sm bg-transparent p-0 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${textClass}`}
			class:flex={keepSuffix > 0}
			title={keepSuffix ? value : undefined}
			aria-label={actionLabel ?? `Open ${label}: ${value}`}
			aria-pressed={active}
			onclick={(event: MouseEvent) => {
				event.stopPropagation();
				onActivate();
			}}
		>
			{#if keepSuffix}
				<span class="truncate">{value.slice(0, -keepSuffix)}</span><span class="shrink-0">{value.slice(-keepSuffix)}</span>
			{:else}
				{value}
			{/if}
		</button>
	{:else}
		<span class={`min-w-0 truncate ${textClass}`}>{value}</span>
	{/if}
	{#if tooltipReady}
	<Tooltip>
		<TooltipTrigger
			id={triggerId}
			type="button"
			class={copyButtonClass}
			aria-label={`Copy ${label}: ${value}`}
			onclick={handleCopy}
			onkeydown={(event: KeyboardEvent) => { if (event.key !== "Escape") event.stopPropagation(); }}
		>
			{#if copied}<Check class="size-3" aria-hidden="true" />{:else}<Copy class="size-3" aria-hidden="true" />{/if}
		</TooltipTrigger>
		<TooltipContent sideOffset={8} class="border bg-popover text-popover-foreground shadow-md">Copy {label}</TooltipContent>
	</Tooltip>
	{:else}
		<button id={triggerId} type="button" class={copyButtonClass} aria-label={`Copy ${label}: ${value}`}
			onpointerenter={() => void activateTooltip(false)} onfocus={() => void activateTooltip(true)}
			onclick={handleCopy} onkeydown={(event: KeyboardEvent) => { if (event.key !== "Escape") event.stopPropagation(); }}>
			{#if copied}<Check class="size-3" aria-hidden="true" />{:else}<Copy class="size-3" aria-hidden="true" />{/if}
		</button>
	{/if}
	<span class="sr-only" role="status" aria-live="polite">{message}</span>
</span>
