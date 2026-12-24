<script lang="ts">
	import { onMount } from "svelte";
	import { Badge, Button, FieldGroup } from "@/components/ui/svelte";
	import SettingsRow from "@/app/svelte/SettingsRow.svelte";
	import { accountTitle, GROUPS_OVERAGE, ignoredGroupText, NO_VISIBLE_ACCESS, NO_VISIBLE_ACCESS_TITLE, readOnlyText, routeText, SIGN_OUT_EVERYWHERE } from "@/lib/account-text";
	import { signOutBrowserEverywhere } from "@/lib/browser-runtime";
	import { USE_BROWSER_DEV_MOCKS } from "@/lib/build-env";
	import { messageFromError } from "@/lib/error-redaction";
	import { signOutDesktopRemoteEverywhere } from "@/lib/remote-runtime";
	import TimestampText from "@/components/TimestampText.svelte";
	import { AccountRead } from "./account.svelte";
	import ConfirmDialog from "./ConfirmDialog.svelte";
	import IdentityFacts from "./IdentityFacts.svelte";
	import UsersPanel from "./UsersPanel.svelte";

	const read = new AccountRead();
	let confirming = $state(false);
	let pending = $state(false);
	let signOutError = $state<string | null>(null);

	onMount(() => void read.load());

	async function signOutEverywhere() {
		pending = true;
		signOutError = null;
		try {
			if (USE_BROWSER_DEV_MOCKS) await signOutDesktopRemoteEverywhere();
			else await signOutBrowserEverywhere();
			confirming = false;
			// A signed-out desktop stays on this page. The browser returns to its sign-in screen.
			if (USE_BROWSER_DEV_MOCKS) await read.load();
		} catch (reason) {
			signOutError = messageFromError(reason);
		} finally {
			pending = false;
		}
	}
</script>

{#if read.error}
	<div class="flex flex-col items-start gap-3">
		<p role="alert" class="text-sm text-destructive">{read.error}</p>
		<Button type="button" size="sm" variant="outline" onclick={() => void read.load()}>Try again</Button>
	</div>
{:else if !read.account}
	<p class="text-sm text-muted-foreground">Loading account…</p>
{:else}
	{@const account = read.account}
	<FieldGroup>
		<SettingsRow title={accountTitle(account)} description={routeText(account.route)}>
			{#if account.user}
				<Button type="button" size="sm" variant="outline" onclick={() => (confirming = true)}>Sign out everywhere</Button>
			{/if}
		</SettingsRow>
		{#if account.hasVisibleAccess === false}
			<div role="status" class="flex flex-col gap-1 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-700 dark:text-amber-200">
				<p class="font-medium">{NO_VISIBLE_ACCESS_TITLE}</p>
				<p>{NO_VISIBLE_ACCESS}</p>
			</div>
		{/if}
		{#if account.route !== "local"}
			<section class="flex flex-col gap-3 rounded-md border bg-card p-3 text-sm" aria-label="Kubernetes access">
				<div class="flex flex-col gap-1">
					<h3 class="font-medium">Kubernetes username</h3>
					{#if account.identityError}<p class="text-destructive">{account.identityError}</p>
					{:else}<p class="select-text break-all font-mono text-xs leading-5">{account.kubernetesUsername ?? "Unknown"}</p>{/if}
				</div>
				<div class="flex flex-col gap-1">
					<h3 class="font-medium">Kubernetes groups</h3>
					<div class="flex flex-wrap gap-1">
						{#each account.kubernetesGroups as group (group)}
							<Badge variant="secondary" class="max-w-full truncate font-mono" title={group}>{group}</Badge>
						{:else}
							<p class="text-muted-foreground">None</p>
						{/each}
					</div>
				</div>
				{#if account.user && (account.user.groupsOverage || account.user.ignoredGroups.length > 0)}
					<div class="flex flex-col gap-1">
						<h3 class="font-medium">Ignored groups</h3>
						{#if account.user.groupsOverage}<p class="text-muted-foreground">{GROUPS_OVERAGE}</p>{/if}
						{#each account.user.ignoredGroups as group, index (index)}
							<p class="break-words text-muted-foreground">{ignoredGroupText(group)}</p>
						{/each}
					</div>
				{/if}
				{#if account.readOnlyCap}
					<div class="flex flex-col gap-1">
						<h3 class="font-medium">Deployment limits</h3>
						<p class="text-muted-foreground">{readOnlyText(account.readOnlyCap)}</p>
					</div>
				{/if}
			</section>
		{/if}
		{#if account.user}
			<section class="flex flex-col gap-2 rounded-md border bg-card p-3 text-sm" aria-label="Identity">
				<h3 class="font-medium">Identity</h3>
				<IdentityFacts user={account.user} />
			</section>
		{/if}
		{#if account.sessions.length > 0}
			<section class="flex flex-col gap-2 rounded-md border bg-card p-3 text-sm" aria-label="Active sessions">
				<h3 class="font-medium">Active sessions</h3>
				<ul class="flex flex-col gap-1">
					{#each account.sessions as session (session.id)}
						<li class="flex flex-wrap items-center gap-2">
							<span>{session.current ? "This session" : "Another session"}</span>
							<Badge variant="outline">{session.connected ? "Connected" : "Disconnected"}</Badge>
							<span class="text-muted-foreground">Opened <TimestampText value={session.openedAt} /></span>
						</li>
					{/each}
				</ul>
			</section>
		{/if}
	</FieldGroup>
	{#if account.user?.usersNamespace}<UsersPanel />{/if}
{/if}

<ConfirmDialog
	review={confirming ? SIGN_OUT_EVERYWHERE : null}
	{pending}
	error={signOutError}
	onCancel={() => (confirming = false)}
	onConfirm={() => void signOutEverywhere()}
/>
