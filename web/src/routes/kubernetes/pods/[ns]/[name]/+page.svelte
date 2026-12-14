<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import StreamLogs from '#lib/components/StreamLogs.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { http } from '#lib/api/client.ts';
	import { age, kube, podReady, podRestarts, podStatus, type Pod } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { dateTime } from '#lib/format.ts';

	const TABS = [
		{ id: 'overview', label: 'Overview' },
		{ id: 'logs', label: 'Logs' },
		{ id: 'json', label: 'JSON' }
	] as const;
	type Tab = (typeof TABS)[number]['id'];

	const api = kube(envs.selectedId!);
	const ns = $derived(page.params.ns ?? '');
	const name = $derived(page.params.name ?? '');
	const tab = $derived<Tab>((TABS.find((t) => t.id === page.url.searchParams.get('tab'))?.id ?? 'overview') as Tab);

	let pod = $state<Pod | null>(null);
	let error = $state<ApiError | null>(null);
	let container = $state('');

	async function load() {
		const r = await http.get<Pod>(`${api.base}/api/v1/namespaces/${encodeURIComponent(ns)}/pods/${encodeURIComponent(name)}`);
		if (r.ok) {
			pod = r.data;
			error = null;
			if (!container) container = r.data?.spec?.containers[0]?.name ?? '';
		} else error = r.error;
	}

	onMount(() => poll(() => void load(), 5000));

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
	{:else if tab === 'logs'}
		{#if (pod.spec?.containers.length ?? 0) > 1}
			<div class="container-select">
				<label for="pod-container" class="muted">Container</label>
				<select id="pod-container" class="input" bind:value={container}>
					{#each pod.spec?.containers ?? [] as c (c.name)}<option value={c.name}>{c.name}</option>{/each}
				</select>
			</div>
		{/if}
		{#key container}
			<StreamLogs framing="raw" open={(signal) => api.podLogs(ns, name, { container: container || undefined, signal })} />
		{/key}
	{:else}
		<pre class="json">{JSON.stringify(pod, null, 2)}</pre>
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
	.container-select {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-bottom: 8px;
	}
	pre.json {
		flex: 1;
	}
</style>
