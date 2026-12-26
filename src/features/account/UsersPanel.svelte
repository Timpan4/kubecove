<script lang="ts">
	import ResourceFact from "@/components/design/ResourceFact.svelte";
	import { onMount } from "svelte";
	import { Badge, Button, Label, Textarea } from "@/components/ui/svelte";
	import { GROUPS_HINT, groupsProblem, NAME_MISMATCH, NOT_SIGNED_IN_YET, parseGroups, personLabel, reviewChange, USER_STATES, USERS_FORBIDDEN } from "@/lib/account-text";
	import type { KubecoveUser, KubecoveUserChange, KubecoveUsers } from "@/lib/account-types";
	import { messageFromError } from "@/lib/error-redaction";
	import { appErrorKind } from "@/lib/friendly-errors";
	import { createTauriClient, listKubecoveUsers, updateKubecoveUser } from "@/lib/tauri";
	import TimestampText from "@/components/TimestampText.svelte";
	import ConfirmDialog from "./ConfirmDialog.svelte";

	const client = createTauriClient();
	let list = $state<KubecoveUsers | null>(null);
	let error = $state<string | null>(null);
	let loading = $state(false);
	let editing = $state<{ user: KubecoveUser; kind: KubecoveUserChange["kind"] } | null>(null);
	let groupsText = $state("");
	let pending = $state(false);
	let changeError = $state<string | null>(null);
	const groups = $derived(parseGroups(groupsText));
	const problem = $derived(editing?.kind === "setGroups" ? groupsProblem(groups) : null);

	onMount(() => void load());

	async function load() {
		loading = true;
		error = null;
		try {
			list = await listKubecoveUsers(client);
		} catch (reason) {
			list = null;
			error = appErrorKind(reason) === "forbidden" ? USERS_FORBIDDEN : messageFromError(reason);
		} finally {
			loading = false;
		}
	}

	function review(user: KubecoveUser, kind: KubecoveUserChange["kind"]) {
		changeError = null;
		groupsText = user.groups.join("\n");
		editing = { user, kind };
	}

	function changeFor(user: KubecoveUser, kind: KubecoveUserChange["kind"]): KubecoveUserChange {
		if (kind === "create") return { kind, issuer: user.issuer, subject: user.subject };
		if (kind === "setGroups") return { kind, groups };
		return { kind };
	}

	async function confirm() {
		if (!editing) return;
		const { user, kind } = editing;
		pending = true;
		changeError = null;
		try {
			await updateKubecoveUser(client, {
				name: user.name,
				resourceVersion: user.resourceVersion,
				change: changeFor(user, kind),
				confirmation: user.name,
			});
			editing = null;
			await load();
		} catch (reason) {
			changeError = messageFromError(reason);
		} finally {
			pending = false;
		}
	}
</script>

<section class="flex min-w-0 flex-col gap-3" aria-label="Users">
	<div class="flex items-center justify-between gap-3">
		<h3 class="text-base font-semibold">Users</h3>
		{#if list}
			<Button type="button" size="sm" variant="outline" disabled={loading} onclick={() => void load()}>Refresh users</Button>
		{/if}
	</div>
	{#if error}
		{#if error === USERS_FORBIDDEN}
			<p class="text-sm text-muted-foreground">{error}</p>
		{:else}
			<div class="flex flex-col items-start gap-3">
				<p role="alert" class="text-sm text-destructive">{error}</p>
				<Button type="button" size="sm" variant="outline" disabled={loading} onclick={() => void load()}>Try again</Button>
			</div>
		{/if}
	{:else if !list}
		<p class="text-sm text-muted-foreground">Loading users…</p>
	{:else}
		{@const users = list}
		<p class="text-sm text-muted-foreground">User objects in namespace {users.namespace}. Changes use your own Kubernetes permissions.</p>
		{#if users.readOnlyReason}<p class="text-sm">{users.readOnlyReason}</p>{/if}
		{#if users.users.length === 0}<p class="text-sm text-muted-foreground">No users yet.</p>{/if}
		<ul class="flex flex-col gap-2">
			{#each users.users as user (user.name)}
				{@const label = personLabel(user)}
				<li class="flex min-w-0 flex-col gap-2 rounded-md border bg-card p-3 text-sm">
					<div class="flex min-w-0 flex-wrap items-center gap-2">
						<span class="min-w-0 truncate font-medium" title={label}>{label}</span>
						<Badge variant={user.state === "blocked" ? "destructive" : user.state === "active" ? "secondary" : "outline"}>{USER_STATES[user.state]}</Badge>
						{#if user.isSelf}<ResourceFact label="You" />{/if}
						<span class="text-xs text-muted-foreground">
							{#if user.lastSignInTime}Last sign-in <TimestampText value={user.lastSignInTime} />{:else}{user.exists ? NOT_SIGNED_IN_YET : "No user object yet"}{/if}
						</span>
					</div>
					<p class="select-text break-all font-mono text-xs text-muted-foreground">{user.name}</p>
					<p class="break-all text-xs text-muted-foreground">{user.subject} at {user.issuer}</p>
					{#if user.kubernetesUsername}<p class="break-all text-xs">Kubernetes username: <span class="font-mono">{user.kubernetesUsername}</span></p>{/if}
					{#if user.groups.length > 0}<p class="break-all text-xs">Groups: <span class="font-mono">{user.groups.join(", ")}</span></p>{/if}
					{#if !user.nameMatches}<p class="text-xs text-destructive">{NAME_MISMATCH}</p>{/if}
					<div class="flex flex-wrap gap-2">
						{#if !user.exists}
							{#if users.canCreate}
								<Button type="button" size="sm" aria-label={`Create user ${label}`} onclick={() => review(user, "create")}>Create user</Button>
							{/if}
						{:else if users.canUpdate}
							{#if users.assignsGroups}
								<Button type="button" size="sm" variant="outline" aria-label={`Edit groups for ${label}`} onclick={() => review(user, "setGroups")}>Edit groups</Button>
							{/if}
							{#if user.blocked}
								<Button type="button" size="sm" variant="outline" aria-label={`Unblock ${label}`} onclick={() => review(user, "unblock")}>Unblock</Button>
							{:else if !user.isSelf}
								<Button type="button" size="sm" variant="outline" class="text-destructive" aria-label={`Block ${label}`} onclick={() => review(user, "block")}>Block</Button>
							{/if}
							<Button type="button" size="sm" variant="outline" aria-label={`Sign out ${label} everywhere`} onclick={() => review(user, "signOutEverywhere")}>Sign out everywhere</Button>
						{/if}
					</div>
				</li>
			{/each}
		</ul>
	{/if}
</section>

<ConfirmDialog
	review={editing ? reviewChange(editing.user, editing.kind) : null}
	destructive={editing?.kind === "block" || editing?.kind === "signOutEverywhere"}
	{pending}
	blocked={problem !== null}
	error={changeError}
	onCancel={() => (editing = null)}
	onConfirm={() => void confirm()}
>
	{#if editing && list}
		<p class="break-words text-xs text-muted-foreground">User {editing.user.name} in namespace {list.namespace}</p>
		{#if editing.kind === "setGroups"}
			<div class="flex flex-col gap-2">
				<Label for="kubecove-groups">KubeCove groups</Label>
				<Textarea id="kubecove-groups" rows={3} class="font-mono text-xs" spellcheck={false} disabled={pending} bind:value={groupsText} />
				<p class="text-xs text-muted-foreground">{GROUPS_HINT}</p>
				{#if problem}<p role="alert" class="text-xs text-destructive">{problem}</p>{/if}
			</div>
		{/if}
	{/if}
</ConfirmDialog>
