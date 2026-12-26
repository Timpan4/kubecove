<script lang="ts">
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/svelte";
	import type { TauriClient } from "@/lib/tauri";
	import ProviderSettings from "./ProviderSettings.svelte";

	let { client, context, kubeconfigEnvVar }: { client: TauriClient; context: string; kubeconfigEnvVar?: string } = $props();
	let open = $state(false);
</script>

<Button variant="outline" size="xs" onclick={() => (open = true)}>Manage providers</Button>
<Dialog {open} onOpenChange={(value: boolean) => (open = value)}>
	<DialogContent class="max-h-[90vh] max-w-xl overflow-y-auto">
		<DialogHeader>
			<DialogTitle>Metrics providers</DialogTitle>
			<DialogDescription>Metric history and cost for {context}. They are also in Settings, External providers.</DialogDescription>
		</DialogHeader>
		<ProviderSettings {client} {context} contexts={[context]} {kubeconfigEnvVar} ready />
		<div class="flex justify-end"><Button size="sm" onclick={() => (open = false)}>Done</Button></div>
	</DialogContent>
</Dialog>
