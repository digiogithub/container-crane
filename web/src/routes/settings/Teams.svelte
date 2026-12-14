<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { teams as teamApi, users } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Team, TeamMembership, User } from '#lib/api/types.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let list = $state<Team[]>([]);
	let people = $state<User[]>([]);
	let error = $state<ApiError | null>(null);
	let selected = $state<Team | null>(null);
	let members = $state<TeamMembership[]>([]);

	let name = $state('');
	let leaders = $state<number[]>([]);
	let formError = $state<string | null>(null);
	let addUser = $state<number | null>(null);
	let addRole = $state<1 | 2>(2);

	const username = (id: number) => people.find((u) => u.Id === id)?.Username ?? `#${id}`;
	const nonMembers = $derived(people.filter((u) => !members.some((m) => m.UserID === u.Id)));

	async function load() {
		const [t, u] = await Promise.all([teamApi.list(), users.list()]);
		if (t.ok) {
			list = (t.data ?? []).slice().sort((a, b) => a.Name.localeCompare(b.Name));
			error = null;
		} else error = t.error;
		if (u.ok) people = u.data ?? [];
		if (selected && !list.some((x) => x.Id === selected!.Id)) selected = null;
	}

	async function loadMembers(team: Team) {
		const r = await teamApi.memberships(team.Id);
		if (r.ok && selected?.Id === team.Id) members = r.data ?? [];
	}

	onMount(() => void load());

	function select(team: Team) {
		selected = team;
		members = [];
		addUser = null;
		void loadMembers(team);
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		formError = null;
		const r = await teamApi.create(name.trim(), leaders);
		if (!r.ok) return void (formError = r.error.text);
		toasts.success(`Team ${name.trim()} created.`);
		name = '';
		leaders = [];
		await load();
		if (r.data) select(r.data);
	}

	async function remove(team: Team) {
		if (!(await confirmer.confirm({ title: 'Delete team', message: `Delete team ${team.Name}? Its role bindings stop applying.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await teamApi.remove(team.Id);
		if (r.ok) toasts.success(`Team ${team.Name} deleted.`);
		void load();
	}

	async function addMember(e: SubmitEvent) {
		e.preventDefault();
		if (!selected || addUser == null) return;
		const r = await teamApi.addMember(selected.Id, addUser, addRole);
		if (r.ok) toasts.success(`${username(addUser)} added to ${selected.Name}.`);
		addUser = null;
		void loadMembers(selected);
	}

	async function toggleRole(m: TeamMembership) {
		if (!selected) return;
		const r = await teamApi.setRole(m.Id, { UserID: m.UserID, TeamID: m.TeamID, Role: m.Role === 1 ? 2 : 1 });
		if (r.ok) toasts.success(`${username(m.UserID)} is now a team ${m.Role === 1 ? 'member' : 'leader'}.`);
		void loadMembers(selected);
	}

	async function removeMember(m: TeamMembership) {
		if (!selected) return;
		const r = await teamApi.removeMember(m.Id);
		if (r.ok) toasts.success(`${username(m.UserID)} removed from ${selected.Name}.`);
		void loadMembers(selected);
	}
</script>

<section class="card">
	<h2>Teams</h2>
	{#if error}<ErrorState {error} onretry={load} />{/if}
	{#if list.length}
		<table class="simple">
			<thead><tr><th>ID</th><th>Name</th><th></th></tr></thead>
			<tbody>
				{#each list as t (t.Id)}
					<tr class:current={selected?.Id === t.Id}>
						<td>{t.Id}</td>
						<td>{t.Name}</td>
						<td class="btn-row">
							<button class="btn small" type="button" onclick={() => select(t)}>Members</button>
							<button class="btn small" type="button" onclick={() => remove(t)}>Delete</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else if !error}
		<p class="muted">No teams yet.</p>
	{/if}
</section>

{#if selected}
	<section class="card">
		<h2>Members of {selected.Name}</h2>
		{#if members.length}
			<table class="simple">
				<thead><tr><th>User</th><th>Role</th><th></th></tr></thead>
				<tbody>
					{#each members as m (m.Id)}
						<tr>
							<td>{username(m.UserID)}</td>
							<td>{m.Role === 1 ? 'Leader' : 'Member'}</td>
							<td class="btn-row">
								<button class="btn small" type="button" onclick={() => toggleRole(m)}>{m.Role === 1 ? 'Make member' : 'Make leader'}</button>
								<button class="btn small" type="button" onclick={() => removeMember(m)}>Remove</button>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="muted">No members.</p>
		{/if}
		<form class="add btn-row" onsubmit={addMember}>
			<label class="sr-only" for="team-add-user">User</label>
			<select id="team-add-user" class="input" bind:value={addUser} required>
				<option value={null} disabled>Add a user…</option>
				{#each nonMembers as u (u.Id)}<option value={u.Id}>{u.Username}</option>{/each}
			</select>
			<label class="sr-only" for="team-add-role">Role</label>
			<select id="team-add-role" class="input" bind:value={addRole}>
				<option value={2}>Member</option>
				<option value={1}>Leader</option>
			</select>
			<button class="btn" type="submit" disabled={addUser == null}>Add</button>
		</form>
	</section>
{/if}

<section class="card">
	<h2>Create a team</h2>
	<form class="form" onsubmit={create}>
		<label>Name <input class="input" required bind:value={name} /></label>
		<fieldset class="members">
			<legend>Leaders</legend>
			{#each people as u (u.Id)}
				<label class="inline"><input type="checkbox" value={u.Id} bind:group={leaders} /> {u.Username}</label>
			{/each}
		</fieldset>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div><button class="btn primary" type="submit">Create team</button></div>
	</form>
</section>

<style>
	tr.current td {
		background: var(--accent-soft);
	}
	.add {
		margin-top: 12px;
	}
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
