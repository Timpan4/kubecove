<script lang="ts">
	let { user }: { user: { userName: string; issuer: string; subject: string } } = $props();
	const facts = $derived([
		["KubeCove user", user.userName],
		["Issuer", user.issuer],
		["Subject", user.subject],
	]);
</script>

<dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm">
	{#each facts as [label, value] (label)}
		<dt class="text-muted-foreground">{label}</dt>
		<dd class="select-text break-all font-mono text-xs leading-5">{value}</dd>
	{/each}
</dl>
