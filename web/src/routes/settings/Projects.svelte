<script lang="ts">
	import { onMount } from 'svelte';
	import { projects as projectApi } from '#lib/api/crane.ts';
	import { kube } from '#lib/api/kube.ts';
	import type { Project, ProjectInput } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily } from '#lib/stores/environments.ts';
	import { projectStore } from '#lib/stores/projects.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { formatLinks, parseLinks } from './projects.ts';

	const kubeEnvs = $derived(envs.list.filter((e) => envFamily(e.kind) === 'kubernetes'));
	let list = $state<Project[]>([]);
	let editing = $state<number | 'new' | null>(null);
	let name = $state('');
	let description = $state('');
	let envId = $state<number | null>(null);
	let selected = $state<string[]>([]);
	let links = $state('');
	let namespaces = $state<string[]>([]);
	let error = $state<string | null>(null);
	let saving = $state(false);

	async function load() {
		const r = await projectApi.list();
		if (r.ok) list = r.data ?? [];
	}
	onMount(load);

	$effect(() => {
		const id = envId;
		if (id == null) return;
		void kube(id)
			.namespaces({ quiet: true })
			.then((r) => {
				if (id !== envId) return;
				namespaces = r.ok ? (r.data?.items ?? []).map((n) => n.metadata.name).sort() : [];
			});
	});

	function edit(p: Project | null) {
		error = null;
		editing = p ? p.id : 'new';
		name = p?.name ?? '';
		description = p?.description ?? '';
		envId = p?.environment_id ?? kubeEnvs[0]?.id ?? null;
		selected = [...(p?.namespaces ?? [])];
		links = formatLinks(p?.links ?? []);
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		if (envId == null || editing == null) return;
		const parsed = parseLinks(links);
		if (typeof parsed === 'string') {
			error = parsed;
			return;
		}
		const body: ProjectInput = { name, description, environment_id: envId, namespaces: selected, links: parsed };
		saving = true;
		const r = editing === 'new' ? await projectApi.create(body) : await projectApi.update(editing, body);
		saving = false;
		if (!r.ok) {
			error = r.error.text;
			return;
		}
		toasts.success(`Project ${name.trim()} saved.`);
		editing = null;
		await load();
		void projectStore.refresh();
	}

	async function remove(p: Project) {
		const ok = await confirmer.confirm({
			title: 'Delete project',
			message: `Delete project ${p.name}? Only the project goes: its namespaces and workloads are not touched.`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await projectApi.remove(p.id);
		if (r.ok) toasts.success(`Project ${p.name} deleted.`);
		await load();
		void projectStore.refresh();
	}

	const envName = (id: number) => envs.list.find((e) => e.id === id)?.name ?? `#${id}`;
</script>

<section class="card">
	<h2>Projects</h2>
	<p class="muted">
		A project gathers the workloads, pods, URLs and warnings of some namespaces of a Kubernetes environment on one page, listed in the sidebar. Users see a project when
		they can reach at least one of its namespaces (see Namespace access), and only those namespaces.
	</p>
	{#if list.length}
		<table class="simple">
			<thead><tr><th>Name</th><th>Environment</th><th>Namespaces</th><th></th></tr></thead>
			<tbody>
				{#each list as p (p.id)}
					<tr>
						<td><a href="/projects/{p.id}">{p.name}</a></td>
						<td>{envName(p.environment_id)}</td>
						<td>{p.namespaces.join(', ')}</td>
						<td class="end">
							<button class="btn small" type="button" onclick={() => edit(p)}>Edit</button>
							<button class="btn small danger" type="button" onclick={() => remove(p)}>Delete</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else}
		<p class="muted">No projects yet.</p>
	{/if}
	{#if editing == null}
		<button class="btn primary" type="button" disabled={kubeEnvs.length === 0} onclick={() => edit(null)}>Add project</button>
		{#if kubeEnvs.length === 0}<p class="muted">Projects need a Kubernetes environment.</p>{/if}
	{:else}
		<form class="form" onsubmit={save}>
			<h3>{editing === 'new' ? 'New project' : `Edit ${name}`}</h3>
			<label>Name <input class="input" required maxlength="100" bind:value={name} /></label>
			<label>Description <textarea class="input" rows="2" maxlength="2000" bind:value={description}></textarea></label>
			<label
				>Environment
				<select class="input" bind:value={envId}>
					{#each kubeEnvs as e (e.id)}<option value={e.id}>{e.name}</option>{/each}
				</select>
			</label>
			<fieldset class="checks">
				<legend>Namespaces</legend>
				{#each [...new Set([...namespaces, ...selected])].sort() as n (n)}
					<label class="inline"><input type="checkbox" value={n} bind:group={selected} /> {n}</label>
				{:else}
					<span class="muted">No namespaces found.</span>
				{/each}
			</fieldset>
			<label
				>Links <span class="muted">(one per line: <code>Label | https://…</code>; ingress hosts are added automatically)</span>
				<textarea class="input mono" rows="3" bind:value={links}></textarea>
			</label>
			{#if error}<p class="form-error">{error}</p>{/if}
			<div class="btn-row">
				<button class="btn" type="button" onclick={() => (editing = null)}>Cancel</button>
				<button class="btn primary" type="submit" disabled={saving || selected.length === 0}>{saving ? 'Saving…' : 'Save project'}</button>
			</div>
		</form>
	{/if}
</section>

<style>
	.simple {
		width: 100%;
		border-collapse: collapse;
		margin-bottom: 12px;
	}
	.simple th,
	.simple td {
		text-align: left;
		padding: 6px 8px;
		border-bottom: 1px solid var(--border);
	}
	.simple .end {
		text-align: right;
		white-space: nowrap;
	}
	.form {
		display: grid;
		gap: 10px;
		margin-top: 12px;
		max-width: 640px;
	}
	.checks {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
		gap: 6px;
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		max-height: 240px;
		overflow: auto;
	}
	.inline {
		display: flex;
		gap: 6px;
		align-items: center;
	}
</style>
