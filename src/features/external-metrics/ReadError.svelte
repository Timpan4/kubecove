<script lang="ts">
	import { Alert, AlertDescription, AlertTitle, Button } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";

	let { title, error, onRetry, retrying = false }: { title: string; error: unknown; onRetry: () => void; retrying?: boolean } = $props();
</script>

<Alert variant="destructive">
	<AlertTitle>{title}</AlertTitle>
	<AlertDescription class="flex flex-col items-start gap-2 text-xs">
		<p class="[overflow-wrap:anywhere]">{messageFromError(error)}</p>
		<Button variant="outline" size="xs" disabled={retrying} onclick={onRetry}>Try again</Button>
	</AlertDescription>
</Alert>
