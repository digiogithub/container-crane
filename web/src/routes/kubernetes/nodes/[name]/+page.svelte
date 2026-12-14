<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import MetricsCharts from '#lib/components/MetricsCharts.svelte';
	import MetricsStatus from '#lib/components/MetricsStatus.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { nodes as nodeApi, type NodeAction } from '#lib/api/crane.ts';
	import type { DrainReport } from '#lib/api/types.ts';
	import { age, kube, nodeReady, podStatus, yamlHref, type Node, type Pod } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { dateTime } from '#lib/format.ts';
	import { parseQuantity, seriesId } from '#lib/metrics.ts';
	import { KubeMetrics } from '#lib/stores/kube-metrics.svelte.ts';

	const env = envs.selectedId!;
	const api = kube(env);
	const name = $derived(page.params.name ?? '');
	let node = $state<Node | null>(null);
	let pods = $state<Pod[]>([]);
	let error = $state<ApiError | null>(null);
	let busy = $state<NodeAction | null>(null);
	let report = $state<DrainReport | null>(null);

	async function load() {
		const [n, p] = await Promise.all([api.get<Node>(`/api/v1/nodes/${encodeURIComponent(name)}`), api.podsOnNode(name, { quiet: true })]);
		if (n.ok) {
			node = n.data;
			error = null;
		} else error = n.error;
		if (p.ok) pods = (p.data?.items ?? []).sort((a, b) => `${a.metadata.namespace}/${a.metadata.name}`.localeCompare(`${b.metadata.namespace}/${b.metadata.name}`));
	}

	onMount(() => poll(() => void load(), 5000));

	// Node metrics are one cluster-wide listing; the worker keeps this node's series.
	const metrics = new KubeMetrics(env, { nodes: true });
	onMount(() => metrics.start());
	const allocatable = $derived({ cpu: parseQuantity(node?.status?.allocatable?.cpu), mem: parseQuantity(node?.status?.allocatable?.memory) });

	async function act(action: NodeAction) {
		if (action === 'drain') {
			const ok = await confirmer.confirm({
				title: 'Drain node',
				message: `Cordon ${name} and evict its pods? DaemonSet and mirror pods are skipped; PodDisruptionBudgets are respected.`,
				confirmLabel: 'Drain',
				danger: true
			});
			if (!ok) return;
		}
		busy = action;
		report = null;
		const r = await nodeApi.action(env, name, action);
		busy = null;
		if (r.ok) {
			toasts.success(`${name}: ${action} done.`);
			if (action === 'drain') report = r.data;
		}
		void load();
	}

	const roles = $derived(
		Object.keys(node?.metadata.labels ?? {})
			.filter((l) => l.startsWith('node-role.kubernetes.io/'))
			.map((l) => l.slice('node-role.kubernetes.io/'.length))
			.join(', ')
	);
</script>

<svelte:head><title>{name} · Nodes · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/kubernetes/nodes">Nodes</a> / {name}
		{#if node}
			<Badge tone={nodeReady(node) ? 'ok' : 'danger'}>{nodeReady(node) ? 'Ready' : 'NotReady'}</Badge>
			{#if node.spec?.unschedulable}<Badge tone="warn">cordoned</Badge>{/if}
		{/if}
	</h1>
	{#if node}
		<div class="btn-row">
			{#if node.spec?.unschedulable}
				<button class="btn" type="button" disabled={!!busy} onclick={() => act('uncordon')}>{busy === 'uncordon' ? 'Uncordoning…' : 'Uncordon'}</button>
			{:else}
				<button class="btn" type="button" disabled={!!busy} onclick={() => act('cordon')}>{busy === 'cordon' ? 'Cordoning…' : 'Cordon'}</button>
			{/if}
			<button class="btn" type="button" disabled={!!busy} onclick={() => act('drain')}>{busy === 'drain' ? 'Draining…' : 'Drain'}</button>
			<a class="btn" href={yamlHref('nodes', { name })}>YAML</a>
		</div>
	{/if}
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if report}
	<section class="card report" aria-live="polite">
		<h2>Drain report</h2>
		<dl class="props">
			<dt>Evicted</dt>
			<dd>{report.evicted.join(', ') || 'none'}</dd>
			<dt>Skipped</dt>
			<dd>{report.skipped.join(', ') || 'none'}</dd>
			<dt>Failed</dt>
			<dd class:form-error={report.failed.length > 0}>{report.failed.join(', ') || 'none'}</dd>
		</dl>
	</section>
{/if}

{#if node}
	<div class="grid">
		<section class="card">
			<h2>Node</h2>
			<dl class="props">
				<dt>Roles</dt>
				<dd>{roles || '—'}</dd>
				<dt>Kubelet</dt>
				<dd>{node.status?.nodeInfo?.kubeletVersion}</dd>
				<dt>Runtime</dt>
				<dd>{node.status?.nodeInfo?.containerRuntimeVersion}</dd>
				<dt>OS</dt>
				<dd>{node.status?.nodeInfo?.osImage} · {node.status?.nodeInfo?.kernelVersion} · {node.status?.nodeInfo?.architecture}</dd>
				<dt>Addresses</dt>
				<dd>{(node.status?.addresses ?? []).map((a) => `${a.type} ${a.address}`).join(', ')}</dd>
				<dt>Capacity</dt>
				<dd>{node.status?.capacity?.cpu} CPU · {node.status?.capacity?.memory} · {node.status?.capacity?.pods} pods</dd>
				<dt>Created</dt>
				<dd>{dateTime(node.metadata.creationTimestamp)}</dd>
				<dt>Taints</dt>
				<dd>{(node.spec?.taints ?? []).map((t) => `${t.key}${t.value ? `=${t.value}` : ''}:${t.effect}`).join(', ') || 'none'}</dd>
			</dl>
		</section>
		<section class="card">
			<h2>Conditions</h2>
			<table class="simple">
				<tbody>
					{#each node.status?.conditions ?? [] as c (c.type)}
						<tr>
							<td>{c.type}</td>
							<td><Badge tone={(c.type === 'Ready') === (c.status === 'True') ? 'ok' : 'warn'}>{c.status}</Badge></td>
							<td class="muted">{c.reason ?? ''}</td>
							<td class="muted">{age(c.lastTransitionTime)}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</section>
	</div>
	<section class="card usage">
		<h2>Usage</h2>
		<MetricsStatus {metrics} />
		<MetricsCharts {metrics} ids={[seriesId.node(name)]} label={() => name} capacity={() => allocatable} />
	</section>
	<section class="card">
		<h2>Pods on this node ({pods.length})</h2>
		<table class="simple">
			<thead><tr><th>Namespace</th><th>Name</th><th>Status</th><th>Age</th></tr></thead>
			<tbody>
				{#each pods as p (p.metadata.uid)}
					<tr>
						<td>{p.metadata.namespace}</td>
						<td><a href="/kubernetes/pods/{encodeURIComponent(p.metadata.namespace ?? '')}/{encodeURIComponent(p.metadata.name)}">{p.metadata.name}</a></td>
						<td>{podStatus(p)}</td>
						<td>{age(p.metadata.creationTimestamp)}</td>
					</tr>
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
	section h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	.usage {
		margin-bottom: 16px;
	}
	.report {
		margin-bottom: 16px;
		border-color: var(--accent);
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
</style>
