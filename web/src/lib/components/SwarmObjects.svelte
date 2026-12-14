<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from './DataTable.svelte';
	import Icon from './Icon.svelte';
	import Modal from './Modal.svelte';
	import ErrorState from './ErrorState.svelte';
	import LiveIndicator from './LiveIndicator.svelte';
	import KeyValueEditor from './KeyValueEditor.svelte';
	import { ICONS } from './icons.ts';
	import type { Column } from './table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { swarm, type SwarmObject, type SwarmObjectKind } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents, type LiveState } from '#lib/stores/docker-events.ts';
	import { kvProblems, kvRecord, type KeyValue } from '#lib/key-values.ts';
	import { fromBase64, objectNameProblem, STACK_LABEL, toBase64 } from '#lib/swarm.ts';
	import { age, dateTime, shortId } from '#lib/format.ts';

	/** Swarm configs or secrets: list, create, delete (secret values are write-only). */
	let { kind }: { kind: SwarmObjectKind } = $props();

	const env = envs.selectedId!;
	const api = swarm(env);
	const secret = $derived(kind === 'secrets');
	const noun = $derived(secret ? 'secret' : 'config');
	const title = $derived(secret ? 'Secrets' : 'Configs');

	let rows = $state<SwarmObject[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let live = $state<LiveState>('connecting');
	let createOpen = $state(false);
	let name = $state('');
	let content = $state('');
	let labels = $state<KeyValue[]>([]);
	let formError = $state<string | null>(null);
	let busy = $state(false);
	let viewing = $state<SwarmObject | null>(null);
	let viewOpen = $state(false);

	async function load() {
		const r = await api.objects(kind);
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
		loaded = true;
	}

	onMount(() => {
		void load();
		return watchDockerEvents(env, [kind === 'secrets' ? 'secret' : 'config'], () => void load(), (s) => (live = s));
	});

	const columns: Column<SwarmObject>[] = [
		{ id: 'name', header: 'Name', value: (o) => o.Spec.Name, width: 'minmax(180px, 2fr)' },
		{ id: 'id', header: 'ID', value: (o) => shortId(o.ID), width: '130px' },
		{ id: 'stack', header: 'Stack', value: (o) => o.Spec.Labels?.[STACK_LABEL] ?? '', width: 'minmax(100px, 1fr)' },
		{ id: 'created', header: 'Created', value: (o) => o.CreatedAt, format: (o) => age(o.CreatedAt), width: '90px', align: 'end' },
		{ id: 'updated', header: 'Updated', value: (o) => o.UpdatedAt, format: (o) => age(o.UpdatedAt), width: '90px', align: 'end' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '80px' }
	];

	function openCreate() {
		name = '';
		content = '';
		labels = [];
		formError = null;
		createOpen = true;
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		formError = objectNameProblem(name) ?? kvProblems(labels, 'Label')[0] ?? (content ? null : `The ${noun} needs content.`);
		if (formError) return;
		busy = true;
		const r = await api.createObject(kind, name.trim(), toBase64(content), kvRecord(labels));
		busy = false;
		if (!r.ok) return void (formError = r.error.text);
		// Do not keep a secret value in memory longer than needed.
		content = '';
		createOpen = false;
		toasts.success(`${secret ? 'Secret' : 'Config'} ${name.trim()} created.`);
		void load();
	}

	async function remove(o: SwarmObject) {
		const ok = await confirmer.confirm({
			title: `Delete ${noun}`,
			message: `Delete ${noun} ${o.Spec.Name}? Services that use it must be updated first (the Engine refuses otherwise).`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await api.removeObject(kind, o.ID);
		if (r.ok) toasts.success(`${secret ? 'Secret' : 'Config'} ${o.Spec.Name} deleted.`);
		void load();
	}

	function view(o: SwarmObject) {
		viewing = o;
		viewOpen = true;
	}

	function decoded(o: SwarmObject): string {
		try {
			return fromBase64(o.Spec.Data ?? '');
		} catch {
			return '(content is not valid base64)';
		}
	}
</script>

<svelte:head><title>{title} · container-crane</title></svelte:head>

<div class="page-header">
	<h1>{title}</h1>
	<div class="btn-row">
		<LiveIndicator state={live} />
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<button class="btn primary" type="button" onclick={openCreate}>Create {noun}</button>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} key={(o) => o.ID} label={title} filterPlaceholder="Filter {title.toLowerCase()}…">
			{#snippet cell(o, column)}
				{#if column.id === 'actions'}
					<span class="row-actions">
						{#if !secret}
							<button class="icon-btn" type="button" title="View content" aria-label="View {o.Spec.Name}" onclick={() => view(o)}><Icon path={ICONS.logs} size={15} /></button>
						{/if}
						<button class="icon-btn danger" type="button" title="Delete" aria-label="Delete {o.Spec.Name}" onclick={() => remove(o)}><Icon path={ICONS.trash} size={15} /></button>
					</span>
				{:else if column.id === 'id'}
					<span class="mono" title={o.ID}>{shortId(o.ID)}</span>
				{:else if column.id === 'created' || column.id === 'updated'}
					{@const t = column.id === 'created' ? o.CreatedAt : o.UpdatedAt}
					<span title={dateTime(t)}>{age(t)}</span>
				{:else}
					{String(column.value(o) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else if !error}
		<p class="muted">Loading {title.toLowerCase()}…</p>
	{/if}
</div>

<Modal bind:open={createOpen} title="Create {noun}" wide onclose={() => (content = '')}>
	<form id="swarm-object-form" class="form" onsubmit={create}>
		<label>Name <input class="input mono" required bind:value={name} autocomplete="off" /></label>
		<label
			>Content
			{#if secret}<span class="hint">Stored encrypted in the Swarm; it cannot be read back here after creation.</span>{/if}
			<textarea class="input mono" rows="10" bind:value={content} autocomplete="off" spellcheck="false"></textarea>
		</label>
		<div>
			<p class="label">Labels</p>
			<KeyValueEditor bind:rows={labels} noun="label" />
		</div>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
	</form>
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (createOpen = false)}>Cancel</button>
		<button class="btn primary" type="submit" form="swarm-object-form" disabled={busy}>{busy ? 'Creating…' : 'Create'}</button>
	{/snippet}
</Modal>

<Modal bind:open={viewOpen} title={viewing?.Spec.Name ?? ''} wide onclose={() => (viewing = null)}>
	{#if viewing}
		<pre class="content mono">{decoded(viewing)}</pre>
		{#if viewing.Spec.Labels && Object.keys(viewing.Spec.Labels).length}
			<dl class="props">
				{#each Object.entries(viewing.Spec.Labels) as [k, v] (k)}<dt class="mono">{k}</dt><dd class="mono">{v}</dd>{/each}
			</dl>
		{/if}
	{/if}
</Modal>

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.content {
		max-height: 50vh;
		overflow: auto;
		margin: 0 0 12px;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		white-space: pre-wrap;
	}
</style>
