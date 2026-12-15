<script lang="ts">
	import { onMount } from 'svelte';
	import { projects as projectApi } from '#lib/api/crane.ts';
	import { kube } from '#lib/api/kube.ts';
	import type { Project, ProjectInput, ProjectResource, ProjectResourceKind } from '#lib/api/types.ts';
	import { RESOURCE_KINDS } from '#lib/project-scope.ts';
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
	/** Namespaces limited to picked resources (others contribute everything). */
	let pickMode = $state<Record<string, boolean>>({});
	/** Picked `kind/name` per namespace. */
	let picks = $state<Record<string, string[]>>({});
	/** Workloads found per namespace, `kind/name`. */
	let available = $state<Record<string, string[]>>({});

	async function loadWorkloads(ns: string) {
		if (envId == null || available[ns]) return;
		const api = kube(envId);
		const o = { quiet: true };
		const [d, s, ds, cj] = await Promise.all([api.deployments(ns, o), api.statefulSets(ns, o), api.daemonSets(ns, o), api.cronJobs(ns, o)]);
		const names = (kind: ProjectResourceKind, r: { ok: boolean; data?: { items?: { metadata: { name: string } }[] } | null }) =>
			r.ok ? (r.data?.items ?? []).map((x) => `${kind}/${x.metadata.name}`) : [];
		available = { ...available, [ns]: [...names('deployment', d), ...names('statefulset', s), ...names('daemonset', ds), ...names('cronjob', cj)].sort() };
	}

	function setPickMode(ns: string, on: boolean) {
		pickMode = { ...pickMode, [ns]: on };
		if (on) void loadWorkloads(ns);
	}

	function togglePick(ns: string, key: string, on: boolean) {
		const cur = picks[ns] ?? [];
		picks = { ...picks, [ns]: on ? [...new Set([...cur, key])] : cur.filter((k) => k !== key) };
	}

	const kindLabel = (k: string) => RESOURCE_KINDS.find((x) => x.kind === k)?.label ?? k;

	async function load() {
		const r = await projectApi.list();
		if (r.ok) list = r.data ?? [];
	}
	onMount(load);

	$effect(() => {
		const id = envId;
		if (id == null) return;
		available = {};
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
		const byNs: Record<string, string[]> = {};
		for (const r of p?.resources ?? []) (byNs[r.namespace] ??= []).push(`${r.kind}/${r.name}`);
		picks = byNs;
		pickMode = Object.fromEntries(Object.keys(byNs).map((ns) => [ns, true]));
		available = {};
		for (const ns of Object.keys(byNs)) void loadWorkloads(ns);
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		if (envId == null || editing == null) return;
		const parsed = parseLinks(links);
		if (typeof parsed === 'string') {
			error = parsed;
			return;
		}
		const resources: ProjectResource[] = [];
		for (const ns of selected) {
			if (!pickMode[ns]) continue;
			const keys = picks[ns] ?? [];
			if (keys.length === 0) {
				error = `Pick at least one resource in ${ns}, or choose all of its resources.`;
				return;
			}
			for (const k of keys) {
				const [kind, rname] = k.split('/') as [ProjectResourceKind, string];
				resources.push({ namespace: ns, kind, name: rname });
			}
		}
		const body: ProjectInput = { name, description, environment_id: envId, namespaces: selected, links: parsed, resources };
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
						<td>{p.namespaces.map((ns) => { const n = p.resources.filter((r) => r.namespace === ns).length; return n ? `${ns} (${n} picked)` : ns; }).join(', ')}</td>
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
			{#if selected.length}
				<fieldset class="scope">
					<legend>Resources</legend>
					{#each [...selected].sort() as ns (ns)}
						<div class="ns-scope">
							<strong>{ns}</strong>
							<label class="inline"><input type="radio" name="scope-{ns}" checked={!pickMode[ns]} onchange={() => setPickMode(ns, false)} /> All resources</label>
							<label class="inline"><input type="radio" name="scope-{ns}" checked={!!pickMode[ns]} onchange={() => setPickMode(ns, true)} /> Pick resources</label>
							{#if pickMode[ns]}
								<div class="picks">
									{#each [...new Set([...(available[ns] ?? []), ...(picks[ns] ?? [])])].sort() as key (key)}
										{@const [kind, rname] = key.split('/')}
										<label class="inline"
											><input type="checkbox" checked={(picks[ns] ?? []).includes(key)} onchange={(e) => togglePick(ns, key, e.currentTarget.checked)} />
											{rname} <span class="muted">{kindLabel(kind ?? '')}</span></label
										>
									{:else}
										<span class="muted">{available[ns] ? 'No workloads in this namespace.' : 'Loading…'}</span>
									{/each}
								</div>
							{/if}
						</div>
					{/each}
					<p class="muted small">Picked resources bring their pods, the services and ingresses in front of them, and their events.</p>
				</fieldset>
			{/if}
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
	.scope {
		display: grid;
		gap: 10px;
		margin: 0;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
	}
	.ns-scope {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 14px;
		align-items: center;
	}
	.picks {
		flex-basis: 100%;
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
		gap: 4px;
		padding-left: 12px;
		max-height: 200px;
		overflow: auto;
	}
</style>
