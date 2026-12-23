<script lang="ts">
	let { text, title, onShow }: {
		text: string;
		/** The section that states the rest. */
		title: string;
		onShow: () => void;
	} = $props();
</script>

<p class="max-w-full break-words">
	{text}
	<button type="button" aria-label={`Show ${title}`} class="font-medium underline underline-offset-2 hover:text-muted-foreground" onclick={onShow}>{title}</button>.
</p>
