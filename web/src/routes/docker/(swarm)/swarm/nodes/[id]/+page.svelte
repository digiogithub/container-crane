<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import KeyValueEditor from '#lib/components/KeyValueEditor.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { swarm, type NodeAvailability, type NodeRole, type Service, type SwarmNode, type Task } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { kvFromRecord, kvProblems, kvRecord, type KeyValue } from '#lib/key-values.ts';
	import { availabilityTone, nodeName, nodeRoleLabel, nodeSpecWith, nodeStateTone, sortTasks, taskName, taskStateTone } from '#lib/swarm.ts';
	import { age, bytes, dateTime, shortId } from '#lib/format.ts';

	const env = envs.selectedId!;
	const api = swarm(env);
	const id = $derived(page.params.id ?? '');

	let node = $state<SwarmNode | null>(null);
	let tasks = $state<Task[]>([]);
	let services = $state<Map<string, string>>(new Map());
	let error = $state<ApiError | null>(null);
	let busy = $state<string | null>(null);
	let labels = $state<KeyValue[]>([]);
	// Labels are taken from the node on first load, after a save and on reset (not on every poll).
	let labelsLoaded = false;
	let labelProblems = $state<string[]>([]);

	const name = $derived(node ? nodeName(node) : id.slice(0, 12));

	async function load() {
		const [n, t, s] = await Promise.all([api.node(id), api.tasks({ node: [id] }, { quiet: true }), api.services({ quiet: true })]);
		if (n.ok && n.data) {
			node = n.data;
			error = null;
			if (!labelsLoaded) {
				labels = kvFromRecord(n.data.Spec.Labels);
				labelsLoaded = true;
			}
		} else if (!n.ok) error = n.error;
		if (t.ok) tasks = sortTasks((t.data ?? []).filter((x) => x.DesiredState === 'running' || x.Status.State === 'running'));
		if (s.ok) services = new Map((s.data ?? []).map((x: Service) => [x.ID, x.Spec.Name]));
	}

	onMount(() => poll(() => void load(), 10_000));

	async function update(changes: { role?: NodeRole; availability?: NodeAvailability; labels?: Record<string, string> }, what: string) {
		if (!node) return false;
		busy = what;
		const r = await api.updateNode(node.ID, node.Version.Index, nodeSpecWith(node.Spec, changes));
		busy = null;
		if (r.ok) toasts.success(`${name}: ${what}.`);
		await load();
		return r.ok;
	}

	async function setAvailability(a: NodeAvailability) {
		if (!node || a === node.Spec.Availability) return;
		if (a === 'drain') {
			const ok = await confirmer.confirm({
				title: 'Drain node',
				message: `Drain ${name}? Swarm stops every task on it and reschedules them on other nodes; no new tasks are placed here until it is active again.`,
				confirmLabel: 'Drain',
				danger: true
			});
			if (!ok) return;
		}
		await update({ availability: a }, `availability set to ${a}`);
	}

	async function setRole(role: NodeRole) {
		if (!node) return;
		const ok = await confirmer.confirm({
			title: role === 'manager' ? 'Promote node' : 'Demote node',
			message:
				role === 'manager'
					? `Promote ${name} to manager? It joins the Raft quorum; keep an odd number of managers.`
					: `Demote ${name} to worker? Make sure the remaining managers keep a quorum.`,
			confirmLabel: role === 'manager' ? 'Promote' : 'Demote',
			danger: role === 'worker'
		});
		if (ok) await update({ role }, role === 'manager' ? 'promoted to manager' : 'demoted to worker');
	}

	async function saveLabels(e: SubmitEvent) {
		e.preventDefault();
		labelProblems = kvProblems(labels, 'Label');
		if (labelProblems.length) return;
		if (await update({ labels: kvRecord(labels) }, 'labels saved')) resetLabels();
	}

	function resetLabels() {
		labels = kvFromRecord(node?.Spec.Labels);
		labelProblems = [];
	}
</script>

<svelte:head><title>{name} · Swarm · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/docker/swarm">Swarm</a> / {name}
		{#if node}
			<Badge tone={nodeStateTone(node.Status.State)}>{node.Status.State}</Badge>
			<Badge tone={availabilityTone(node.Spec.Availability)}>{node.Spec.Availability}</Badge>
		{/if}
	</h1>
	{#if node}
		<div class="btn-row">
			<label class="sr-only" for="node-availability">Availability</label>
			<select id="node-availability" class="input" disabled={!!busy} value={node.Spec.Availability} onchange={(e) => setAvailability(e.currentTarget.value as NodeAvailability)}>
				<option value="active">Active</option>
				<option value="pause">Pause (no new tasks)</option>
				<option value="drain">Drain (move tasks away)</option>
			</select>
			{#if node.Spec.Role === 'worker'}
				<button class="btn" type="button" disabled={!!busy} onclick={() => setRole('manager')}>Promote to manager</button>
			{:else}
				<button class="btn" type="button" disabled={!!busy || !!node.ManagerStatus?.Leader} title={node.ManagerStatus?.Leader ? 'The leader cannot be demoted from here' : ''} onclick={() => setRole('worker')}
					>Demote to worker</button
				>
			{/if}
		</div>
	{/if}
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if node}
	<div class="grid">
		<section class="card">
			<h2>Node</h2>
			<dl class="props">
				<dt>ID</dt>
				<dd class="mono">{node.ID}</dd>
				<dt>Role</dt>
				<dd>{nodeRoleLabel(node)}{node.ManagerStatus?.Reachability ? ` · ${node.ManagerStatus.Reachability}` : ''}</dd>
				<dt>Address</dt>
				<dd class="mono">{node.Status.Addr ?? '—'}{node.ManagerStatus?.Addr ? ` (manager ${node.ManagerStatus.Addr})` : ''}</dd>
				<dt>Engine</dt>
				<dd>{node.Description?.Engine?.EngineVersion ?? '—'}</dd>
				<dt>Platform</dt>
				<dd>{node.Description?.Platform?.OS ?? ''} {node.Description?.Platform?.Architecture ?? ''}</dd>
				<dt>Resources</dt>
				<dd>{(node.Description?.Resources?.NanoCPUs ?? 0) / 1e9} CPU · {bytes(node.Description?.Resources?.MemoryBytes)}</dd>
				{#if node.Status.Message}<dt>Status</dt><dd>{node.Status.Message}</dd>{/if}
				<dt>Created</dt>
				<dd>{dateTime(node.CreatedAt)}</dd>
				<dt>Updated</dt>
				<dd>{dateTime(node.UpdatedAt)}</dd>
			</dl>
			{#if node.Description?.Engine?.Labels && Object.keys(node.Description.Engine.Labels).length}
				<h3>Engine labels</h3>
				<dl class="props">
					{#each Object.entries(node.Description.Engine.Labels) as [k, v] (k)}<dt class="mono">{k}</dt><dd class="mono">{v}</dd>{/each}
				</dl>
			{/if}
		</section>
		<section class="card">
			<h2>Node labels</h2>
			<p class="hint">Used by placement constraints, e.g. <code class="mono">node.labels.zone==a</code>.</p>
			<form class="form" onsubmit={saveLabels}>
				<KeyValueEditor bind:rows={labels} noun="label" keyPlaceholder="zone" valuePlaceholder="a" />
				{#each labelProblems as p (p)}<p class="form-error" role="alert">{p}</p>{/each}
				<div class="btn-row">
					<button class="btn primary" type="submit" disabled={!!busy}>{busy === 'labels saved' ? 'Saving…' : 'Save labels'}</button>
					<button class="btn" type="button" onclick={resetLabels}>Reset</button>
				</div>
			</form>
		</section>
	</div>
	<section class="card">
		<h2>Tasks on this node ({tasks.length})</h2>
		<table class="simple">
			<thead><tr><th>Task</th><th>Service</th><th>State</th><th>Image</th><th>Since</th></tr></thead>
			<tbody>
				{#each tasks as t (t.ID)}
					{@const svc = services.get(t.ServiceID) ?? shortId(t.ServiceID)}
					<tr>
						<td class="mono">{taskName(t, svc)}</td>
						<td><a href="/docker/services/{t.ServiceID}">{svc}</a></td>
						<td><Badge tone={taskStateTone(t.Status.State)}>{t.Status.State}</Badge></td>
						<td class="mono">{(t.Spec?.ContainerSpec?.Image ?? '').replace(/@sha256:[0-9a-f]+$/, '')}</td>
						<td title={dateTime(t.Status.Timestamp)}>{age(t.Status.Timestamp)}</td>
					</tr>
				{:else}
					<tr><td colspan="5" class="muted">No running tasks.</td></tr>
				{/each}
			</tbody>
		</table>
	</section>
{/if}

<style>
	h1 {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(420px, 1fr));
		gap: 16px;
		margin-bottom: 16px;
	}
	h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	h3 {
		margin: 14px 0 8px;
		font-size: 13px;
	}
	.hint {
		margin: 0 0 8px;
	}
</style>
