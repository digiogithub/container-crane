<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import MetricsCharts from '#lib/components/MetricsCharts.svelte';
	import MetricsStatus from '#lib/components/MetricsStatus.svelte';
	import StreamLogs from '#lib/components/StreamLogs.svelte';
	import KubeYaml from '#lib/components/KubeYaml.svelte';
	import TerminalSession from '#lib/terminal/TerminalSession.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { ApiError as ApiErr, http, type ApiResult } from '#lib/api/client.ts';
	import { age, kube, objectPath, podReady, podRestarts, podSocketUrl, podStatus, validPodCommand, type Pod } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { dateTime } from '#lib/format.ts';
	import { seriesId } from '#lib/metrics.ts';
	import { KubeMetrics } from '#lib/stores/kube-metrics.svelte.ts';

	const TABS = [
		{ id: 'overview', label: 'Overview' },
		{ id: 'logs', label: 'Logs' },
		{ id: 'console', label: 'Console' },
		{ id: 'yaml', label: 'YAML' }
	] as const;
	type Tab = (typeof TABS)[number]['id'];

	const api = kube(envs.selectedId!);
	const ns = $derived(page.params.ns ?? '');
	const name = $derived(page.params.name ?? '');
	const tab = $derived<Tab>((TABS.find((t) => t.id === page.url.searchParams.get('tab'))?.id ?? 'overview') as Tab);

	let pod = $state<Pod | null>(null);
	let error = $state<ApiError | null>(null);
	let container = $state('');
	let command = $state('sh');
	let session = $state(0);

	async function connect(): Promise<ApiResult<string>> {
		if (!validPodCommand(command)) return { ok: false, error: new ApiErr('invalid', 'The command must be one program name (letters, digits and /._-), without arguments.') };
		return { ok: true, data: podSocketUrl(envs.selectedId!, ns, name, container, command) };
	}

	async function load() {
		const r = await http.get<Pod>(`${api.base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}`);
		if (r.ok) {
			pod = r.data;
			error = null;
			if (!container) container = r.data?.spec?.containers[0]?.name ?? '';
		} else error = r.error;
	}

	onMount(() => poll(() => void load(), 5000));

	// Usage of this pod only (one object per poll, not the namespace listing).
	const metrics = new KubeMetrics(envs.selectedId!, { pod: { namespace: page.params.ns ?? '', name: page.params.name ?? '' } });
	onMount(() => metrics.start());
	const containers = $derived((pod?.spec?.containers ?? []).map((c) => c.name));
	const usageIds = $derived(containers.length > 1 ? [seriesId.pod(ns, name), ...containers.map((c) => seriesId.container(ns, name, c))] : [seriesId.pod(ns, name)]);
	const usageLabel = (id: string) => (id.startsWith('container/') ? (id.split('/').at(-1) ?? id) : containers.length > 1 ? 'pod total' : name);

	function selectTab(t: Tab) {
		const url = new URL(page.url.href);
		if (t === 'overview') url.searchParams.delete('tab');
		else url.searchParams.set('tab', t);
		void goto(url, { replace: true, reset: false });
	}

	async function remove() {
		if (!(await confirmer.confirm({ title: 'Delete pod', message: `Delete pod ${ns}/${name}?`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await api.deletePod(ns, name);
		if (r.ok) {
			toasts.success(`Pod ${name} deleted.`);
			void goto('/kubernetes/pods');
		}
	}
</script>

<svelte:head><title>{name} · Pods · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/kubernetes/pods">Pods</a> / <span class="muted">{ns}/</span>{name}
		{#if pod}<Badge tone={podStatus(pod) === 'Running' ? 'ok' : 'warn'}>{podStatus(pod)}</Badge>{/if}
	</h1>
	<button class="btn" type="button" onclick={remove}>Delete</button>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="tabs" role="tablist" aria-label="Pod">
	{#each TABS as t (t.id)}
		<button type="button" role="tab" aria-selected={tab === t.id} onclick={() => selectTab(t.id)}>{t.label}</button>
	{/each}
</div>

<div class="panel" role="tabpanel">
	{#if !pod}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else if tab === 'overview'}
		<section class="card">
			<dl class="props">
				<dt>Namespace</dt>
				<dd>{ns}</dd>
				<dt>Node</dt>
				<dd>{pod.spec?.nodeName ?? '—'}</dd>
				<dt>IP</dt>
				<dd>{pod.status?.podIP ?? '—'}</dd>
				<dt>Ready</dt>
				<dd>{podReady(pod)} · {podRestarts(pod)} restarts</dd>
				<dt>Created</dt>
				<dd>{dateTime(pod.metadata.creationTimestamp)} ({age(pod.metadata.creationTimestamp)} ago)</dd>
				{#if pod.metadata.ownerReferences?.length}<dt>Owner</dt><dd>{pod.metadata.ownerReferences.map((o) => `${o.kind}/${o.name}`).join(', ')}</dd>{/if}
				<dt>Containers</dt>
				<dd>
					{#each pod.spec?.containers ?? [] as c (c.name)}
						{@const st = pod.status?.containerStatuses?.find((s) => s.name === c.name)}
						<div><strong>{c.name}</strong> <span class="mono">{c.image}</span> {st ? `· ${st.ready ? 'ready' : 'not ready'} · ${st.restartCount} restarts` : ''}</div>
					{/each}
				</dd>
			</dl>
		</section>
		<section class="card usage">
			<h2>Usage</h2>
			<MetricsStatus {metrics} />
			<MetricsCharts {metrics} ids={usageIds} label={usageLabel} />
		</section>
	{:else if tab === 'logs' || tab === 'console'}
		{#if (pod.spec?.containers.length ?? 0) > 1 || tab === 'console'}
			<div class="container-select">
				<label for="pod-container" class="muted">Container</label>
				<select id="pod-container" class="input" bind:value={container}>
					{#each pod.spec?.containers ?? [] as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
				</select>
				{#if tab === 'console'}
					<label for="pod-command" class="muted">Command</label>
					<input id="pod-command" class="input mono command" bind:value={command} />
					<button class="btn small" type="button" onclick={() => session++}>Open</button>
				{/if}
			</div>
		{/if}
		{#if tab === 'logs'}
			{#key container}
				<StreamLogs framing="raw" open={(signal) => api.podLogs(ns, name, { container: container || undefined, signal })} />
			{/key}
		{:else if podStatus(pod) !== 'Running'}
			<div class="card"><p>The pod is not running ({podStatus(pod)}).</p></div>
		{:else}
			{#key `${container}:${session}`}
				<TerminalSession {connect} />
			{/key}
		{/if}
	{:else}
		<KubeYaml env={envs.selectedId!} path={objectPath('pods', { name, namespace: ns })} />
	{/if}
</div>

<style>
	h1 {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
		overflow-wrap: anywhere;
	}
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.panel {
		flex: 1;
		min-height: 0;
		display: flex;
		flex-direction: column;
	}
	.usage {
		margin-top: 16px;
	}
	.usage h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	.container-select {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-bottom: 8px;
	}
	.command {
		width: 140px;
	}
</style>
