<script lang="ts">
	import { onMount } from 'svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { groups as groupApi, tags as tagApi } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { EndpointGroup, Tag } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	let groupList = $state<EndpointGroup[]>([]);
	let tagList = $state<Tag[]>([]);
	let error = $state<ApiError | null>(null);

	let editing = $state<EndpointGroup | null>(null);
	let gName = $state('');
	let gDescription = $state('');
	let gTags = $state<number[]>([]);
	let gError = $state<string | null>(null);
	let tName = $state('');
	let tError = $state<string | null>(null);

	const tagName = (id: number) => tagList.find((t) => t.ID === id)?.Name ?? `#${id}`;
	const envCount = (g: EndpointGroup) => envs.list.filter((e) => e.group_id === g.Id).length;

	async function load() {
		const [g, t] = await Promise.all([groupApi.list(), tagApi.list()]);
		if (g.ok) {
			groupList = g.data ?? [];
			error = null;
		} else error = g.error;
		if (t.ok) tagList = t.data ?? [];
	}

	onMount(() => void load());

	function edit(g: EndpointGroup | null) {
		editing = g;
		gName = g?.Name ?? '';
		gDescription = g?.Description ?? '';
		gTags = [...(g?.TagIds ?? [])];
		gError = null;
	}

	async function saveGroup(e: SubmitEvent) {
		e.preventDefault();
		gError = null;
		const r = editing
			? await groupApi.update(editing.Id, { Name: gName.trim(), Description: gDescription, TagIDs: gTags })
			: await groupApi.create(gName.trim(), gDescription, gTags);
		if (!r.ok) return void (gError = r.error.text);
		toasts.success(`Group ${gName.trim()} ${editing ? 'updated' : 'created'}.`);
		edit(null);
		void load();
	}

	async function removeGroup(g: EndpointGroup) {
		if (!(await confirmer.confirm({ title: 'Delete group', message: `Delete group ${g.Name}? Its environments move to Unassigned.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await groupApi.remove(g.Id);
		if (r.ok) toasts.success(`Group ${g.Name} deleted.`);
		void load();
		void envs.refresh();
	}

	async function createTag(e: SubmitEvent) {
		e.preventDefault();
		tError = null;
		const r = await tagApi.create(tName.trim());
		if (!r.ok) return void (tError = r.error.text);
		tName = '';
		void load();
	}

	async function removeTag(t: Tag) {
		if (!(await confirmer.confirm({ title: 'Delete tag', message: `Delete tag ${t.Name}? It is removed from every environment and group.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await tagApi.remove(t.ID);
		if (r.ok) toasts.success(`Tag ${t.Name} deleted.`);
		void load();
	}
</script>

{#if error}<ErrorState {error} onretry={load} />{/if}

<section class="card">
	<h2>Environment groups</h2>
	<p class="muted">Groups bundle environments for access control (bind a role to a group) and organisation. Assign an environment to a group from the Environments page.</p>
	<table class="simple">
		<thead><tr><th>Name</th><th>Description</th><th>Tags</th><th>Environments</th><th></th></tr></thead>
		<tbody>
			{#each groupList as g (g.Id)}
				<tr>
					<td>{g.Name}</td>
					<td>{g.Description}</td>
					<td>{(g.TagIds ?? []).map(tagName).join(', ')}</td>
					<td>{envCount(g)}</td>
					<td class="btn-row">
						<button class="btn small" type="button" onclick={() => edit(g)}>Edit</button>
						<button class="btn small" type="button" disabled={g.Id === 1} title={g.Id === 1 ? 'The default group cannot be deleted' : undefined} onclick={() => removeGroup(g)}>Delete</button>
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
</section>

<section class="card">
	<h2>{editing ? `Edit group ${editing.Name}` : 'Create a group'}</h2>
	<form class="form" onsubmit={saveGroup}>
		<label>Name <input class="input" required bind:value={gName} /></label>
		<label>Description <input class="input" bind:value={gDescription} /></label>
		{#if tagList.length}
			<fieldset class="checks">
				<legend>Tags</legend>
				{#each tagList as t (t.ID)}<label class="inline"><input type="checkbox" value={t.ID} bind:group={gTags} /> {t.Name}</label>{/each}
			</fieldset>
		{/if}
		{#if gError}<p class="form-error" role="alert">{gError}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="submit">{editing ? 'Save' : 'Create group'}</button>
			{#if editing}<button class="btn" type="button" onclick={() => edit(null)}>Cancel</button>{/if}
		</div>
	</form>
</section>

<section class="card">
	<h2>Tags</h2>
	<div class="tags">
		{#each tagList as t (t.ID)}
			<span class="tag">{t.Name} <span class="muted">({Object.keys(t.Endpoints ?? {}).length})</span><button type="button" aria-label="Delete tag {t.Name}" onclick={() => removeTag(t)}>×</button></span>
		{:else}
			<span class="muted">No tags yet.</span>
		{/each}
	</div>
	<form class="btn-row add" onsubmit={createTag}>
		<label class="sr-only" for="tag-name">Tag name</label>
		<input id="tag-name" class="input" required placeholder="New tag" bind:value={tName} />
		<button class="btn" type="submit">Add tag</button>
	</form>
	{#if tError}<p class="form-error" role="alert">{tError}</p>{/if}
</section>

<style>
	.checks {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
	}
	.tags {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.tag {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		padding: 2px 4px 2px 10px;
		border: 1px solid var(--border);
		border-radius: 999px;
		background: var(--bg-muted);
	}
	.tag button {
		border: 0;
		background: none;
		cursor: pointer;
		color: var(--fg-muted);
		font-size: 15px;
	}
	.add {
		margin-top: 12px;
	}
</style>
