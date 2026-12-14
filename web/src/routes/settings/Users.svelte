<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { mcpGrants, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { User, UserRole } from '#lib/api/types.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let list = $state<User[]>([]);
	let error = $state<ApiError | null>(null);
	let username = $state('');
	let password = $state('');
	let role = $state<UserRole>(2);
	let formError = $state<string | null>(null);
	let mcpUsers = $state<number[]>([]);
	let mcpRoles = $state<number[]>([]);

	async function load() {
		const r = await users.list();
		if (r.ok) {
			list = (r.data ?? []).slice().sort((a, b) => a.Username.localeCompare(b.Username));
			error = null;
		} else error = r.error;
		const g = await mcpGrants.list();
		if (g.ok && g.data) {
			mcpUsers = g.data.users;
			mcpRoles = g.data.global ? g.data.roles : [];
		}
	}

	/** Grants or revokes MCP management tools for one user. */
	async function setMcp(u: User, enabled: boolean) {
		const r = await mcpGrants.set('user', u.Id, enabled);
		if (!r.ok) return void load();
		mcpUsers = enabled ? [...mcpUsers, u.Id] : mcpUsers.filter((x) => x !== u.Id);
		toasts.success(`MCP management tools ${enabled ? 'granted to' : 'revoked from'} ${u.Username}.`);
	}

	onMount(() => void load());

	async function create(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		const r = await users.create(username.trim(), password, role);
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(`User ${username.trim()} created${password ? '' : ' (single sign-on only)'}.`);
		username = '';
		password = '';
		role = 2;
		void load();
	}

	async function remove(u: User) {
		if (!(await confirmer.confirm({ title: 'Delete user', message: `Delete ${u.Username}? Their API keys stop working.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await users.remove(u.Id);
		if (r.ok) toasts.success(`User ${u.Username} deleted.`);
		else if (r.error.kind === 'conflict') toasts.error(r.error.details || 'The last administrator cannot be deleted.');
		void load();
	}
</script>

<section class="card">
	<h2>Users</h2>
	{#if error}<ErrorState {error} onretry={load} />{/if}
	<table class="simple">
		<thead><tr><th>ID</th><th>Username</th><th>Role</th><th title="MCP management tools for this user's agents (granted individually; roles and teams in Instance settings)">Agent management</th><th></th></tr></thead>
		<tbody>
			{#each list as u (u.Id)}
				<tr>
					<td>{u.Id}</td>
					<td>{u.Username}{#if u.Id === session.user?.Id}<span class="muted"> (you)</span>{/if}</td>
					<td>{u.Role === 1 ? 'Administrator' : 'User'}</td>
					<td
						><label class="inline"
							><input type="checkbox" checked={mcpUsers.includes(u.Id)} onchange={(e) => setMcp(u, e.currentTarget.checked)} aria-label={`MCP management tools for ${u.Username}`} />
							{#if mcpRoles.includes(u.Role)}<span class="muted">also via role</span>{/if}</label
						></td
					>
					<td><button class="btn small" type="button" disabled={u.Id === session.user?.Id} onclick={() => remove(u)}>Delete</button></td>
				</tr>
			{/each}
		</tbody>
	</table>
</section>

<section class="card">
	<h2>Create a user</h2>
	<form class="form" onsubmit={create}>
		<label>Username <span class="hint">For single sign-on users, any name; link their email in Authentication.</span><input class="input" required bind:value={username} /></label>
		<label
			>Password <span class="hint">Leave empty for a user who only signs in with single sign-on.</span>
			<input class="input" type="password" autocomplete="new-password" bind:value={password} />
		</label>
		<label
			>Role
			<select class="input" bind:value={role}>
				<option value={2}>User</option>
				<option value={1}>Administrator</option>
			</select>
		</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div><button class="btn primary" type="submit">Create user</button></div>
	</form>
</section>
