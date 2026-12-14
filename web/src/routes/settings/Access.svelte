<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { roleBindings, teams, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { BindingRole, RoleBinding, User } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	const ROLES: { id: BindingRole; label: string; hint: string }[] = [
		{ id: 'environment_administrator', label: 'Environment administrator', hint: 'everything in the environment' },
		{ id: 'operator', label: 'Operator', hint: 'operate existing resources (start, stop, exec, logs)' },
		{ id: 'helpdesk', label: 'Helpdesk', hint: 'read everything, no changes' },
		{ id: 'standard_user', label: 'Standard user', hint: 'create and manage own resources' },
		{ id: 'read_only_user', label: 'Read-only user', hint: 'read, no secrets' }
	];

	let list = $state<RoleBinding[]>([]);
	let people = $state<User[]>([]);
	let error = $state<ApiError | null>(null);

	let subjectKind = $state<'user' | 'team'>('user');
	let subjectId = $state<number | null>(null);
	let scopeKind = $state<'environment' | 'environment_group'>('environment');
	let scopeId = $state<number | null>(null);
	let role = $state<BindingRole>('read_only_user');
	let formError = $state<string | null>(null);

	let teamName = $state('');
	let teamMembers = $state<number[]>([]);
	let teamError = $state<string | null>(null);

	const roleLabel = (r: BindingRole) => ROLES.find((x) => x.id === r)?.label ?? r;
	const subjectLabel = (b: RoleBinding) => (b.subject.kind === 'user' ? `user ${people.find((u) => u.Id === b.subject.id)?.Username ?? `#${b.subject.id}`}` : `team #${b.subject.id}`);
	const scopeLabel = (b: RoleBinding) =>
		b.scope.kind === 'environment' ? `environment ${envs.list.find((e) => e.id === b.scope.id)?.name ?? `#${b.scope.id}`}` : `environment group #${b.scope.id}`;

	async function load() {
		const [r, u] = await Promise.all([roleBindings.list(), users.list()]);
		if (r.ok) {
			list = r.data ?? [];
			error = null;
		} else error = r.error;
		if (u.ok) people = u.data ?? [];
	}

	onMount(() => void load());

	async function add(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		if (subjectId == null || scopeId == null) return void (formError = 'Choose who and where.');
		const r = await roleBindings.put({ subject: { kind: subjectKind, id: Number(subjectId) }, scope: { kind: scopeKind, id: Number(scopeId) }, role });
		if (!r.ok) return void (formError = r.error.text);
		toasts.success('Access granted.');
		void load();
	}

	async function remove(b: RoleBinding) {
		if (b.id == null) return;
		if (!(await confirmer.confirm({ title: 'Remove access', message: `Remove ${roleLabel(b.role)} for ${subjectLabel(b)} on ${scopeLabel(b)}?`, confirmLabel: 'Remove', danger: true }))) return;
		const r = await roleBindings.remove(b.id);
		if (r.ok) toasts.success('Access removed.');
		void load();
	}

	async function createTeam(e: SubmitEvent) {
		e.preventDefault();
		teamError = null;
		const r = await teams.create(teamName.trim(), teamMembers);
		if (!r.ok) return void (teamError = r.error.text);
		toasts.success(`Team ${teamName.trim()} created with id ${r.data?.id}.`);
		subjectKind = 'team';
		subjectId = r.data?.id ?? null;
		teamName = '';
		teamMembers = [];
	}
</script>

<section class="card">
	<h2>Role bindings</h2>
	<p class="muted">Administrators see every environment. Other users only see environments where a binding gives them (or one of their teams) a role.</p>
	{#if error}<ErrorState {error} onretry={load} />{/if}
	{#if list.length}
		<table class="simple">
			<thead><tr><th>Who</th><th>Where</th><th>Role</th><th></th></tr></thead>
			<tbody>
				{#each list as b, i (b.id ?? i)}
					<tr>
						<td>{subjectLabel(b)}</td>
						<td>{scopeLabel(b)}</td>
						<td>{roleLabel(b.role)}</td>
						<td><button class="btn small" type="button" disabled={b.id == null} onclick={() => remove(b)}>Remove</button></td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">No bindings yet.</p>
	{/if}
</section>

<section class="card">
	<h2>Grant access</h2>
	<form class="form grid" onsubmit={add}>
		<label
			>Subject
			<select class="input" bind:value={subjectKind} onchange={() => (subjectId = null)}>
				<option value="user">User</option>
				<option value="team">Team</option>
			</select>
		</label>
		{#if subjectKind === 'user'}
			<label
				>User
				<select class="input" bind:value={subjectId} required>
					<option value={null} disabled>Choose…</option>
					{#each people as u (u.Id)}<option value={u.Id}>{u.Username}</option>{/each}
				</select>
			</label>
		{:else}
			<label>Team ID <input class="input" type="number" min="1" required bind:value={subjectId} /></label>
		{/if}
		<label
			>Scope
			<select class="input" bind:value={scopeKind} onchange={() => (scopeId = null)}>
				<option value="environment">Environment</option>
				<option value="environment_group">Environment group</option>
			</select>
		</label>
		{#if scopeKind === 'environment'}
			<label
				>Environment
				<select class="input" bind:value={scopeId} required>
					<option value={null} disabled>Choose…</option>
					{#each envs.list as env (env.id)}<option value={env.id}>{env.name}</option>{/each}
				</select>
			</label>
		{:else}
			<label>Group ID <input class="input" type="number" min="1" required bind:value={scopeId} /></label>
		{/if}
		<label
			>Role
			<select class="input" bind:value={role}>
				{#each ROLES as r (r.id)}<option value={r.id}>{r.label} — {r.hint}</option>{/each}
			</select>
		</label>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div><button class="btn primary" type="submit">Grant</button></div>
	</form>
</section>

<section class="card">
	<h2>Create a team</h2>
	<form class="form" onsubmit={createTeam}>
		<label>Name <input class="input" required bind:value={teamName} /></label>
		<fieldset class="members">
			<legend>Members</legend>
			{#each people as u (u.Id)}
				<label class="inline"><input type="checkbox" value={u.Id} bind:group={teamMembers} /> {u.Username}</label>
			{/each}
		</fieldset>
		{#if teamError}<p class="form-error" role="alert">{teamError}</p>{/if}
		<div><button class="btn primary" type="submit">Create team</button></div>
	</form>
</section>

<style>
	.members {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
	}
	.members legend {
		font-weight: 600;
		font-size: 13px;
	}
</style>
