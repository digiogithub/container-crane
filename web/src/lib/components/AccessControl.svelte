<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from './Badge.svelte';
	import { resourceControls, teams as teamApi, users as userApi } from '#lib/api/crane.ts';
	import type { ResourceControl, ResourceControlType } from '#lib/api/types.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { accessForm, accessMode, accessPayload, accessProblem, accessRights, ownershipLabel, ownershipTone, type AccessForm } from '#lib/ownership.ts';

	/** "Access control" panel of a stack or custom template: who besides administrators may use it. */
	interface Props {
		control: ResourceControl | null | undefined;
		/** Used to create a control when there is none (administrators only). */
		resourceId: string;
		type: ResourceControlType;
		/** What the resource is called in sentences, e.g. "stack". */
		noun: string;
		onsaved?: (rc: ResourceControl) => void;
	}
	let { control, resourceId, type, noun, onsaved }: Props = $props();

	let userNames = $state(new Map<number, string>());
	let teamNames = $state(new Map<number, string>());
	let form = $state<AccessForm>({ mode: 'administrators', users: [], teams: [] });
	let editing = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	const viewer = $derived({ id: session.user?.Id ?? 0, admin: session.isAdmin });
	const rights = $derived(accessRights(control, viewer));
	const mode = $derived(accessMode(control));
	// Subjects the control lists but this viewer cannot see by name stay selectable.
	const userIds = $derived([...new Set([...userNames.keys(), ...form.users])].sort((a, b) => a - b));
	const teamIds = $derived([...new Set([...teamNames.keys(), ...form.teams])].sort((a, b) => a - b));

	onMount(async () => {
		const [u, t] = await Promise.all([userApi.list(), teamApi.list()]);
		if (u.ok) userNames = new Map((u.data ?? []).map((x) => [x.Id, x.Username]));
		if (t.ok) teamNames = new Map((t.data ?? []).map((x) => [x.Id, x.Name]));
	});

	function start() {
		form = accessForm(control);
		error = null;
		editing = true;
	}

	function toggle(list: 'users' | 'teams', id: number, on: boolean) {
		form[list] = on ? [...form[list], id] : form[list].filter((x) => x !== id);
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		error = accessProblem(form, viewer);
		if (error) return;
		busy = true;
		const body = accessPayload(form);
		const r = control ? await resourceControls.update(control.Id, body) : await resourceControls.create({ ...body, ResourceID: resourceId, Type: type });
		busy = false;
		if (!r.ok) return void (error = r.error.text);
		editing = false;
		toasts.success('Access control saved.');
		if (r.data) onsaved?.(r.data);
	}
</script>

<section class="card access">
	<h2>Access control</h2>
	<p>
		<Badge tone={ownershipTone(mode)}>{mode}</Badge>
		{#if mode === 'restricted'}<span class="muted">{ownershipLabel(control, { users: userNames, teams: teamNames })}</span>{/if}
	</p>
	<p class="muted">
		{#if mode === 'public'}Every user who can reach the environment can use this {noun}.
		{:else if mode === 'administrators'}Only administrators can use this {noun}.
		{:else}Administrators and the users and teams listed can use this {noun}.{/if}
	</p>
	{#if !editing}
		{#if rights.edit}
			<button class="btn" type="button" onclick={start}>Change access</button>
		{:else if !session.isAdmin}
			<p class="hint">Only administrators{control ? ' and the users the control lists' : ''} can change it.</p>
		{/if}
	{:else}
		<form class="form" onsubmit={save}>
			<fieldset>
				<legend class="sr-only">Access</legend>
				<label class="inline"><input type="radio" name="access-mode" value="public" bind:group={form.mode} /> Public</label>
				<label class="inline" title={rights.adminsOnly ? '' : 'Only administrators can choose this'}
					><input type="radio" name="access-mode" value="administrators" disabled={!rights.adminsOnly} bind:group={form.mode} /> Administrators only</label
				>
				<label class="inline"><input type="radio" name="access-mode" value="restricted" bind:group={form.mode} /> Restricted</label>
			</fieldset>
			{#if form.mode === 'restricted'}
				<div class="pick">
					<div>
						<p class="label">Users</p>
						{#each userIds as id (id)}
							{@const self = id === viewer.id}
							<label class="inline"
								><input
									type="checkbox"
									checked={form.users.includes(id)}
									disabled={self && !rights.removeSelf && form.users.includes(id)}
									onchange={(e) => toggle('users', id, e.currentTarget.checked)}
								/>
								{userNames.get(id) ?? `user #${id}`}{self ? ' (you)' : ''}</label
							>
						{:else}<p class="muted">No users.</p>{/each}
					</div>
					<div>
						<p class="label">Teams</p>
						{#each teamIds as id (id)}
							<label class="inline"
								><input type="checkbox" checked={form.teams.includes(id)} onchange={(e) => toggle('teams', id, e.currentTarget.checked)} />
								{teamNames.get(id) ?? `team #${id}`}</label
							>
						{:else}<p class="muted">No teams.</p>{/each}
					</div>
				</div>
				{#if !viewer.admin}<p class="hint">You only see yourself and your own teams; administrators can grant access to anyone.</p>{/if}
			{/if}
			{#if error}<p class="form-error" role="alert">{error}</p>{/if}
			<div class="btn-row">
				<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
				<button class="btn" type="button" onclick={() => (editing = false)}>Cancel</button>
			</div>
		</form>
	{/if}
</section>

<style>
	.access {
		margin-bottom: 16px;
	}
	h2 {
		margin: 0 0 8px;
		font-size: 15px;
	}
	p {
		margin: 0 0 8px;
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	fieldset {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 16px;
		margin: 0;
		padding: 0;
		border: 0;
	}
	.pick {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
		gap: 12px;
	}
	.pick > div {
		display: grid;
		align-content: start;
		gap: 4px;
	}
	.label {
		font-weight: 600;
		font-size: 13px;
	}
</style>
