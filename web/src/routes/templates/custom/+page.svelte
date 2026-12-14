<script lang="ts">
	import { onMount } from 'svelte';
	import DataTable from '#lib/components/DataTable.svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import DeployDialog from './DeployDialog.svelte';
	import type { Column } from '#lib/components/table.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import { customTemplates, type CustomTemplate, type CustomTemplateType } from '#lib/api/templates.ts';
	import { teams as teamApi, users as userApi } from '#lib/api/crane.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { accessMode, ownershipLabel, ownershipTone, type Names } from '#lib/ownership.ts';
	import { CUSTOM_TEMPLATE_TYPES, customTypeLabel } from '#lib/templates.ts';

	let rows = $state<CustomTemplate[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let type = $state<CustomTemplateType | 0>(0);
	let names = $state<Names>({ users: new Map(), teams: new Map() });
	let deploying = $state<CustomTemplate | null>(null);

	async function load() {
		const r = await customTemplates.list(type || undefined);
		loaded = true;
		if (r.ok) {
			rows = r.data ?? [];
			error = null;
		} else error = r.error;
	}

	onMount(() => {
		void (async () => {
			const [u, t] = await Promise.all([userApi.list(), teamApi.list()]);
			names = {
				users: new Map(u.ok ? (u.data ?? []).map((x) => [x.Id, x.Username]) : []),
				teams: new Map(t.ok ? (t.data ?? []).map((x) => [x.Id, x.Name]) : [])
			};
		})();
	});

	$effect(() => {
		void type;
		void load();
	});

	const canEdit = (t: CustomTemplate) => session.isAdmin || t.CreatedByUserId === session.user?.Id;

	async function remove(t: CustomTemplate) {
		if (!(await confirmer.confirm({ title: 'Delete template', message: `Delete the custom template ${t.Title}? Stacks deployed from it are not affected.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await customTemplates.remove(t.Id);
		if (r.ok) toasts.success(`Template ${t.Title} deleted.`);
		void load();
	}

	const columns: Column<CustomTemplate>[] = [
		{ id: 'title', header: 'Title', value: (t) => t.Title, width: 'minmax(180px, 2fr)' },
		{ id: 'type', header: 'Type', value: (t) => customTypeLabel(t.Type), width: '110px' },
		{ id: 'description', header: 'Description', value: (t) => t.Description, width: 'minmax(200px, 3fr)' },
		{ id: 'source', header: 'Source', value: (t) => (t.GitConfig ? 'git' : 'file'), width: '70px' },
		{ id: 'by', header: 'Author', value: (t) => names.users.get(t.CreatedByUserId) ?? `#${t.CreatedByUserId}`, width: '110px' },
		{ id: 'ownership', header: 'Ownership', value: (t) => ownershipLabel(t.ResourceControl, names), width: 'minmax(120px, 1fr)' },
		{ id: 'actions', header: '', value: () => '', sortable: false, filterable: false, width: '150px' }
	];
</script>

<svelte:head><title>Custom templates · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Custom templates</h1>
	<div class="btn-row">
		<button class="btn" type="button" onclick={load}>Refresh</button>
		<a class="btn primary" href="/templates/custom/new">Add template</a>
	</div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

<div class="fill">
	{#if loaded}
		<DataTable {rows} {columns} key={(t) => t.Id} label="Custom templates" filterPlaceholder="Filter templates…">
			{#snippet toolbar()}
				<label class="sr-only" for="ct-type">Type</label>
				<select id="ct-type" class="input" bind:value={type}>
					<option value={0}>All types</option>
					{#each CUSTOM_TEMPLATE_TYPES as t (t.type)}<option value={t.type}>{t.label}</option>{/each}
				</select>
			{/snippet}
			{#snippet cell(t, column)}
				{#if column.id === 'title'}
					<a href="/templates/custom/{t.Id}">{t.Title}</a>
				{:else if column.id === 'ownership'}
					<span title={ownershipLabel(t.ResourceControl, names)}><Badge tone={ownershipTone(accessMode(t.ResourceControl))}>{accessMode(t.ResourceControl)}</Badge></span>
				{:else if column.id === 'actions'}
					<span class="btn-row">
						<button class="btn small" type="button" disabled={t.Type === 1} title={t.Type === 1 ? 'Swarm is not supported yet' : ''} onclick={() => (deploying = t)}>Deploy</button>
						{#if canEdit(t)}<button class="btn small" type="button" onclick={() => remove(t)}>Delete</button>{/if}
					</span>
				{:else}
					{String(column.value(t) ?? '')}
				{/if}
			{/snippet}
		</DataTable>
	{:else if !error}
		<p class="muted">Loading templates…</p>
	{/if}
</div>

<DeployDialog bind:template={deploying} />

<style>
	.fill {
		flex: 1;
		min-height: 0;
	}
	a.btn {
		text-decoration: none;
	}
</style>
