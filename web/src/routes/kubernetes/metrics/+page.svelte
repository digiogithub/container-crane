<script lang="ts">
	import { onMount } from 'svelte';
	import MetricsCharts from '#lib/components/MetricsCharts.svelte';
	import MetricsStatus from '#lib/components/MetricsStatus.svelte';
	import { kube } from '#lib/api/kube.ts';
	import { formatCores, formatMemory, parseQuantity, seriesId, type Latest } from '#lib/metrics.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { KubeMetrics, METRICS_INTERVAL_MS, METRICS_WINDOW_MS } from '#lib/stores/kube-metrics.svelte.ts';

	// Cluster usage from metrics-server: nodes, then the pods of the selected namespace
	// (or all namespaces) summed per namespace and application. Polling and aggregation
	// happen in the metrics worker; this page only asks for what it draws.
	const env = envs.selectedId!;
	const ns = kubeNs.current;
	const metrics = new KubeMetrics(env, { nodes: true, namespace: ns });
	const TOP = 8;
	const POD_ROWS = 25;

	let allocatable = $state<Record<string, { cpu: number; mem: number }>>({});
	let nodes = $state<Latest[]>([]);
	let namespaces = $state<Latest[]>([]);
	let apps = $state<Latest[]>([]);
	let pods = $state<Latest[]>([]);
	let sortBy = $state<'cpu' | 'mem'>('cpu');

	onMount(() => {
		void kube(env)
			.nodes({ quiet: true })
			.then((r) => {
				if (!r.ok) return;
				allocatable = Object.fromEntries(
					(r.data?.items ?? []).map((n) => [n.metadata.name, { cpu: parseQuantity(n.status?.allocatable?.cpu), mem: parseQuantity(n.status?.allocatable?.memory) }])
				);
			});
		return metrics.start();
	});

	$effect(() => {
		if (metrics.tick === 0) return;
		void Promise.all([metrics.latest('node'), metrics.latest('ns'), metrics.latest('app'), metrics.latest('pod')]).then(([n, s, a, p]) => {
			nodes = n;
			namespaces = s;
			apps = a;
			pods = p;
		});
	});

	const tail = (id: string, parts: number) => id.split('/').slice(-parts).join('/');
	const nodeName = (id: string) => tail(id, 1);
	const nsName = (id: string) => tail(id, 1);
	const appLabel = (id: string) => {
		const [, n = '', a = ''] = id.split('/');
		return ns ? a : `${a} (${n})`;
	};
	const podHref = (id: string) => {
		const [, n = '', p = ''] = id.split('/');
		return `/kubernetes/pods/${encodeURIComponent(n)}/${encodeURIComponent(p)}`;
	};

	const total = $derived.by(() => {
		const all = Object.values(allocatable);
		return all.length ? { cpu: all.reduce((a, n) => a + (Number.isFinite(n.cpu) ? n.cpu : 0), 0), mem: all.reduce((a, n) => a + (Number.isFinite(n.mem) ? n.mem : 0), 0) } : undefined;
	});
	const nodeIds = $derived(nodes.slice(0, TOP).map((l) => l.id));
	const nsIds = $derived(namespaces.slice(0, TOP).map((l) => l.id));
	const appIds = $derived(apps.slice(0, TOP).map((l) => l.id));
	const podRows = $derived([...pods].sort((a, b) => b[sortBy] - a[sortBy]).slice(0, POD_ROWS));
	const pct = (v: number, of: number | undefined) => (of && Number.isFinite(of) && of > 0 ? `${Math.round((v / of) * 100)}%` : '—');
	const scopeLabel = ns ? `namespace ${ns}` : 'all namespaces';
</script>

<svelte:head><title>Metrics · Kubernetes · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Metrics</h1>
	<span class="muted small">From metrics-server · every {METRICS_INTERVAL_MS / 1000} s · up to the last {METRICS_WINDOW_MS / 60_000} min</span>
</div>

<MetricsStatus {metrics} />

{#if metrics.state === 'loading'}
	<p class="muted">Loading metrics…</p>
{:else if metrics.state === 'ready'}
	<section class="card">
		<h2>Cluster <span class="muted">({nodes.length} {nodes.length === 1 ? 'node' : 'nodes'})</span></h2>
		<MetricsCharts {metrics} ids={[seriesId.cluster()]} label={() => 'All nodes'} capacity={() => total} />
	</section>

	{#if nodes.length > 1}
		<section class="card">
			<h2>Nodes</h2>
			<MetricsCharts {metrics} ids={nodeIds} label={nodeName} capacity={(id) => allocatable[nodeName(id)]} />
		</section>
	{/if}

	<section class="card">
		<h2>Node usage</h2>
		<table class="simple">
			<thead><tr><th>Node</th><th class="num">CPU</th><th class="num">CPU %</th><th class="num">Memory</th><th class="num">Memory %</th></tr></thead>
			<tbody>
				{#each nodes as n (n.id)}
					{@const a = allocatable[nodeName(n.id)]}
					<tr>
						<td><a href="/kubernetes/nodes/{encodeURIComponent(nodeName(n.id))}">{nodeName(n.id)}</a></td>
						<td class="num">{formatCores(n.cpu)}</td>
						<td class="num">{pct(n.cpu, a?.cpu)}</td>
						<td class="num">{formatMemory(n.mem)}</td>
						<td class="num">{pct(n.mem, a?.mem)}</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</section>

	<section class="card">
		<h2>{ns ? `Namespace ${ns}` : 'Namespaces'}</h2>
		{#if namespaces.length}
			<MetricsCharts {metrics} ids={ns ? [seriesId.pods(ns)] : nsIds} label={ns ? () => `${ns} (all pods)` : nsName} />
			{#if !ns}
				<table class="simple">
					<thead><tr><th>Namespace</th><th class="num">Pods</th><th class="num">CPU</th><th class="num">Memory</th></tr></thead>
					<tbody>
						{#each namespaces as n (n.id)}
							<tr>
								<td>{nsName(n.id)}</td>
								<td class="num">{n.pods ?? ''}</td>
								<td class="num">{formatCores(n.cpu)}</td>
								<td class="num">{formatMemory(n.mem)}</td>
							</tr>
						{/each}
					</tbody>
				</table>
			{/if}
		{:else}
			<p class="muted">No pod metrics in {scopeLabel} yet.</p>
		{/if}
	</section>

	{#if apps.length}
		<section class="card">
			<h2>Applications <span class="muted small">(pods grouped by their app label)</span></h2>
			<MetricsCharts {metrics} ids={appIds} label={appLabel} />
			<table class="simple">
				<thead><tr><th>Application</th><th class="num">Pods</th><th class="num">CPU</th><th class="num">Memory</th></tr></thead>
				<tbody>
					{#each apps as a (a.id)}
						<tr>
							<td>{appLabel(a.id)}</td>
							<td class="num">{a.pods ?? ''}</td>
							<td class="num">{formatCores(a.cpu)}</td>
							<td class="num">{formatMemory(a.mem)}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</section>
	{/if}

	{#if pods.length}
		<section class="card">
			<div class="row">
				<h2>Top pods <span class="muted small">({Math.min(POD_ROWS, pods.length)} of {pods.length}, {scopeLabel})</span></h2>
				<div class="btn-row" role="group" aria-label="Sort pods by">
					<button class="btn small" type="button" aria-pressed={sortBy === 'cpu'} onclick={() => (sortBy = 'cpu')}>By CPU</button>
					<button class="btn small" type="button" aria-pressed={sortBy === 'mem'} onclick={() => (sortBy = 'mem')}>By memory</button>
				</div>
			</div>
			<table class="simple">
				<thead><tr><th>Pod</th>{#if !ns}<th>Namespace</th>{/if}<th class="num">CPU</th><th class="num">Memory</th></tr></thead>
				<tbody>
					{#each podRows as p (p.id)}
						<tr>
							<td><a href={podHref(p.id)}>{tail(p.id, 1)}</a></td>
							{#if !ns}<td>{p.id.split('/')[1]}</td>{/if}
							<td class="num">{formatCores(p.cpu)}</td>
							<td class="num">{formatMemory(p.mem)}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</section>
	{/if}
{/if}

<style>
	section {
		margin-bottom: 16px;
	}
	section h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	.small {
		font-size: 12px;
		font-weight: normal;
	}
	.row {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 8px;
		flex-wrap: wrap;
	}
	table {
		margin-top: 12px;
	}
	.num {
		text-align: right;
		font-variant-numeric: tabular-nums;
	}
	[aria-pressed='true'] {
		border-color: var(--accent);
		color: var(--accent);
	}
</style>
