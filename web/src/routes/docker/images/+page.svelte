<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import LiveIndicator from '#lib/components/LiveIndicator.svelte';
	import { ICONS } from '#lib/components/icons.ts';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { docker, type ImageSummary, type PullProgress } from '#lib/api/docker.ts';
	import { streamJson } from '#lib/api/stream.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { age, bytes, dateTime, shortId } from '#lib/format.ts';

	const env = envs.selectedId!;
	const api = docker(env);

	let rows = $state<ImageSummary[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');

	let pullOpen = $state(false);
	let pullRef = $state('');
	let pulling = $state(false);
	let pullError = $state<string | null>(null);
	let layers = $state<Record<string, string>>({});
	let pullLog = $state<string[]>([]);
	let pullCtrl: AbortController | null = null;

	async function load() {
		const r = await api.images();
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		void load();
		const stop = watchDockerEvents(env, ['image'], () => void load(), (s) => (live = s));
		return () => {
			stop();
			pullCtrl?.abort();
		};
	});

	const tags = (i: ImageSummary) => (i.RepoTags ?? []).filter((t) => t !== '<none>:<none>');
	const label = (i: ImageSummary) => tags(i).join(', ') || (i.RepoDigests?.[0]?.split('@')[0] ?? '<none>') + ' (untagged)';

	const columns: Column<ImageSummary>[] = [
		{ id: 'tags', header: 'Tags', value: label, width: 'minmax(220px, 2fr)' },
		{ id: 'id', header: 'ID', value: (i) => shortId(i.Id), width: '130px' },
		{ id: 'size', header: 'Size', value: (i) => i.Size, format: (i) => bytes(i.Size), width: '100px', align: 'end' },
		{ id: 'used', header: 'Containers', value: (i) => (i.Containers >= 0 ? i.Containers : ''), width: '100px', align: 'end' },
		{ id: 'created', header: 'Created', value: (i) => i.Created, format: (i) => age(i.Created), width: '90px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '60px' }
	];

	async function remove(i: ImageSummary) {
		const answer = await confirmer.ask({
			title: 'Remove image',
			message: `Remove ${label(i)} (${shortId(i.Id)})?`,
			confirmLabel: 'Remove',
			danger: true,
			option: 'Force (also untag from all repositories / remove if used by stopped containers)'
		});
		if (!answer.confirmed) return;
		const r = await api.removeImage(tags(i)[0] && tags(i).length === 1 ? tags(i)[0]! : i.Id, answer.option);
		if (r.ok) toasts.success(`Image ${label(i)} removed.`);
		void load();
	}

	function openPull() {
		pullRef = '';
		pullError = null;
		layers = {};
		pullLog = [];
		pullOpen = true;
	}

	async function pull(e: SubmitEvent) {
		e.preventDefault();
		const ref = pullRef.trim();
		if (!ref) return;
		pulling = true;
		pullError = null;
		layers = {};
		pullLog = [];
		pullCtrl = new AbortController();
		const r = await streamJson<PullProgress>(
			'POST',
			api.pullPath(ref),
			(p) => {
				if (p.error || p.errorDetail) pullError = p.errorDetail?.message ?? p.error ?? 'Pull failed';
				else if (p.id && p.status && !p.status.startsWith('Pulling from')) layers = { ...layers, [p.id]: `${p.status}${p.progress ? ` ${p.progress}` : ''}` };
				else if (p.status) pullLog = [...pullLog, p.status];
			},
			{ signal: pullCtrl.signal, timeout: 60_000 }
		);
		pulling = false;
		if (!r.ok) pullError = r.error.text;
		else if (r.data !== 'end' && !pullError) pullError = r.data === 'aborted' ? 'Pull cancelled.' : 'Connection lost during the pull.';
		if (!pullError) {
			toasts.success(`Pulled ${ref}.`);
			void load();
		}
	}
</script>

<svelte:head><title>Images · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Images</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<a class="btn" href="/docker/images/build">Build image</a>
		<button class="btn primary" type="button" onclick={openPull}>Pull image</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} key={(i) => i.Id} label="Images" filterPlaceholder="Filter images…">
			{#snippet cell(i, column)}
				{#if column.id === 'actions'}
					<button class="icon-btn danger" type="button" title="Remove" aria-label="Remove {label(i)}" onclick={() => remove(i)}><Icon path={ICONS.trash} size={15} /></button>
				{:else if column.id === 'created'}
					<span title={dateTime(i.Created)}>{age(i.Created)}</span>
				{:else if column.id === 'id'}
					<span class="mono" title={i.Id}>{shortId(i.Id)}</span>
				{:else}
					{column.format ? column.format(i) : String(column.value(i) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else}
		<p class="muted">Loading images…</p>
	{/if}
</div>

<Modal bind:open={pullOpen} title="Pull image" wide onclose={() => pullCtrl?.abort()}>
	<form id="pull-form" class="form" onsubmit={pull}>
		<label
			>Image <span class="hint">Name with optional tag or digest, e.g. nginx:1.27-alpine or ghcr.io/org/app:2.1</span>
			<input class="input mono" required bind:value={pullRef} placeholder="nginx:latest" disabled={pulling} />
		</label>
	</form>
	{#if pullLog.length || Object.keys(layers).length}
		<div class="progress mono" aria-live="polite">
			{#each Object.entries(layers) as [id, text] (id)}<div><span class="muted">{id}</span> {text}</div>{/each}
			{#each pullLog as line, i (i)}<div>{line}</div>{/each}
		</div>
	{/if}
	{#if pullError}<p class="form-error" role="alert">{pullError}</p>{/if}
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (pulling ? pullCtrl?.abort() : (pullOpen = false))}>{pulling ? 'Cancel' : 'Close'}</button>
		<button class="btn primary" type="submit" form="pull-form" disabled={pulling}>{pulling ? 'Pulling…' : 'Pull'}</button>
	{/snippet}
</Modal>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	.progress {
		margin-top: 12px;
		max-height: 280px;
		overflow: auto;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		white-space: pre-wrap;
	}
</style>
