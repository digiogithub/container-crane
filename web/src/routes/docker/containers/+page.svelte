<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import LiveIndicator from '#lib/components/LiveIndicator.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { containerName, docker, formatPorts, type ContainerAction, type ContainerSummary } from '#lib/api/docker.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { age, dateTime } from '#lib/format.ts';
	import { stateTone } from './state.ts';

	const env = envs.selectedId!;
	const api = docker(env);

	let rows = $state<ContainerSummary[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');
	let busy = $state<Record<string, boolean>>({});
	let show = $state<'all' | 'running' | 'stopped'>('all');

	const visible = $derived(show === 'all' ? rows : rows.filter((c) => (c.State === 'running') === (show === 'running')));

	async function load() {
		const r = await api.containers();
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		void load();
		return watchDockerEvents(env, ['container'], () => void load(), (s) => (live = s));
	});

	const columns: Column<ContainerSummary>[] = [
		{ id: 'name', header: 'Name', value: containerName, width: 'minmax(160px, 1.3fr)' },
		{ id: 'image', header: 'Image', value: (c) => c.Image, width: 'minmax(140px, 1.3fr)' },
		{ id: 'state', header: 'State', value: (c) => c.State, width: '110px' },
		{ id: 'status', header: 'Status', value: (c) => c.Status, width: 'minmax(120px, 1fr)' },
		{ id: 'ports', header: 'Ports', value: (c) => formatPorts(c.Ports), width: 'minmax(100px, 1fr)' },
		{ id: 'created', header: 'Created', value: (c) => c.Created, format: (c) => age(c.Created), width: '80px', align: 'end' },
		{ id: 'actions', header: 'Actions', value: () => '', sortable: false, filterable: false, width: '200px' }
	];

	async function act(c: ContainerSummary, action: ContainerAction) {
		busy = { ...busy, [c.Id]: true };
		const r = await api.action(c.Id, action);
		busy = { ...busy, [c.Id]: false };
		if (r.ok) toasts.success(`${containerName(c)}: ${action} done.`);
		void load();
	}

	async function remove(c: ContainerSummary) {
		const running = c.State === 'running';
		const answer = await confirmer.ask({
			title: 'Remove container',
			message: `Remove ${containerName(c)}?${running ? ' It is running and will be stopped (forced removal).' : ''} This cannot be undone.`,
			confirmLabel: 'Remove',
			danger: true,
			option: 'Also remove its anonymous volumes'
		});
		if (!answer.confirmed) return;
		busy = { ...busy, [c.Id]: true };
		const r = await api.remove(c.Id, running, answer.option);
		busy = { ...busy, [c.Id]: false };
		if (r.ok) toasts.success(`${containerName(c)} removed.`);
		void load();
	}
</script>

<svelte:head><title>Containers · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Containers</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<a class="btn primary" href="/docker/containers/new">Add container</a>
	</div>
</div>

{#if error}
	<ErrorState {error} onretry={load} />
{/if}

<div class="fill">
	{#if loaded}
		<DataTable rows={visible} {columns} key={(c) => c.Id} label="Containers" filterPlaceholder="Filter containers…">
			{#snippet toolbar()}
				<label class="sr-only" for="containers-show">Show</label>
				<select id="containers-show" class="input" bind:value={show}>
					<option value="all">All</option>
					<option value="running">Running</option>
					<option value="stopped">Not running</option>
				</select>
			{/snippet}
			{#snippet cell(c, column)}
				{#if column.id === 'name'}
					<a href="/docker/containers/{c.Id}" title={c.Id}>{containerName(c)}</a>
				{:else if column.id === 'state'}
					<Badge tone={stateTone(c.State, c.Status)}>{c.State}</Badge>
				{:else if column.id === 'created'}
					<span title={dateTime(c.Created)}>{age(c.Created)}</span>
				{:else if column.id === 'actions'}
					{@const running = c.State === 'running'}
					{@const b = busy[c.Id]}
					<span class="row-actions">
						{#if running}
							<button class="icon-btn" type="button" title="Stop" aria-label="Stop {containerName(c)}" disabled={b} onclick={() => act(c, 'stop')}><Icon path={ICONS.stop} size={15} /></button>
						{:else}
							<button class="icon-btn" type="button" title="Start" aria-label="Start {containerName(c)}" disabled={b} onclick={() => act(c, 'start')}><Icon path={ICONS.play} size={15} /></button>
						{/if}
						<button class="icon-btn" type="button" title="Restart" aria-label="Restart {containerName(c)}" disabled={b} onclick={() => act(c, 'restart')}><Icon path={ICONS.restart} size={15} /></button>
						<button class="icon-btn" type="button" title="Kill" aria-label="Kill {containerName(c)}" disabled={b || !running} onclick={() => act(c, 'kill')}><Icon path={ICONS.kill} size={15} /></button>
						<a class="icon-btn" href="/docker/containers/{c.Id}?tab=logs" title="Logs" aria-label="Logs of {containerName(c)}"><Icon path={ICONS.logs} size={15} /></a>
						<a class="icon-btn" href="/docker/containers/{c.Id}?tab=console" title="Console" aria-label="Console of {containerName(c)}" class:disabled={!running}><Icon path={ICONS.terminal} size={15} /></a>
						<button class="icon-btn danger" type="button" title="Remove" aria-label="Remove {containerName(c)}" disabled={b} onclick={() => remove(c)}><Icon path={ICONS.trash} size={15} /></button>
					</span>
				{:else}
					{column.format ? column.format(c) : String(column.value(c) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else}
		<p class="muted">Loading containers…</p>
	{/if}
</div>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	.disabled {
		opacity: 0.35;
	}
	a.btn.primary {
		text-decoration: none;
		color: var(--accent-fg);
	}
</style>
