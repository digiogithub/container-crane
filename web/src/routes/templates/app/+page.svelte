<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import Badge from '#lib/components/Badge.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { appTemplates, type AppTemplate } from '#lib/api/templates.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily } from '#lib/stores/environments.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { APP_TEMPLATE_TYPES, containerPrefillQuery, filterTemplates, isSwarmAppTemplate, noteText, safeLogo, templateCategories, templateEnvVars } from '#lib/templates.ts';
	import { setStackDraft, stackNameFrom } from '#lib/stack-draft.ts';

	let list = $state<AppTemplate[]>([]);
	let loaded = $state(false);
	let error = $state<ApiError | null>(null);
	let query = $state('');
	let category = $state('');
	let selected = $state<AppTemplate | null>(null);
	let open = $state(false);
	let busy = $state(false);

	const categories = $derived(templateCategories(list));
	const shown = $derived(filterTemplates(list, query, category));
	const hasDocker = $derived(envs.list.some((e) => envFamily(e.kind) === 'docker'));

	async function load() {
		const r = await appTemplates.list();
		loaded = true;
		if (r.ok) {
			list = [...(r.data?.templates ?? [])].sort((a, b) => a.title.localeCompare(b.title));
			error = null;
		} else error = r.error;
	}

	onMount(() => void load());

	function show(t: AppTemplate) {
		selected = t;
		open = true;
	}

	async function deploy(t: AppTemplate) {
		if (!hasDocker) return void toasts.warn('Add a Docker environment first.');
		envs.ensureFamily('docker');
		if (t.type === 1) {
			if (!t.image) return void toasts.error('This template has no image.');
			open = false;
			return void goto(`/docker/containers/new?${containerPrefillQuery(t)}`);
		}
		if (!t.repository?.url) return void toasts.error('This template has no repository to read the stack file from.');
		busy = true;
		const r = await appTemplates.file(t.id);
		busy = false;
		if (!r.ok) return;
		setStackDraft({
			family: 'docker',
			swarm: isSwarmAppTemplate(t.type),
			name: stackNameFrom(t.name || t.title),
			file: r.data?.FileContent ?? '',
			env: templateEnvVars(t),
			source: `From app template ${t.title}`
		});
		open = false;
		void goto('/stacks/new?draft=1');
	}
</script>

<svelte:head><title>App templates · container-crane</title></svelte:head>

<div class="page-header">
	<h1>App templates</h1>
	<div class="btn-row"><button class="btn" type="button" onclick={load}>Refresh</button></div>
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if !loaded}
	<p class="muted">Loading templates…</p>
{:else if !error && !list.length}
	<div class="card empty">
		<h2>No app templates</h2>
		<p class="muted">
			App templates come from a JSON document an administrator publishes for this instance.
			{#if session.isAdmin}Set its URL under <a href="/settings?tab=instance">Settings › Instance</a>.{:else}Ask an administrator to set the templates URL.{/if}
		</p>
		<p class="muted">Meanwhile, <a href="/templates/custom">custom templates</a> let you keep your own compose and Kubernetes files.</p>
	</div>
{:else if list.length}
	<div class="filters">
		<input class="input" type="search" placeholder="Search templates…" aria-label="Search templates" bind:value={query} data-filter-input />
		<label class="sr-only" for="tpl-category">Category</label>
		<select id="tpl-category" class="input" bind:value={category}>
			<option value="">All categories</option>
			{#each categories as c (c)}<option value={c}>{c}</option>{/each}
		</select>
		<span class="muted">{shown.length} of {list.length}</span>
	</div>
	<ul class="gallery">
		{#each shown as t (t.id)}
			{@const logo = safeLogo(t.logo)}
			<li>
				<button type="button" class="tile card" onclick={() => show(t)}>
					{#if logo}<img src={logo} alt="" width="40" height="40" loading="lazy" referrerpolicy="no-referrer" />{:else}<span class="ph" aria-hidden="true">{t.title[0]?.toUpperCase()}</span>{/if}
					<span class="text">
						<strong>{t.title}</strong>
						<span class="meta"><Badge tone="info">{APP_TEMPLATE_TYPES[t.type] ?? `type ${t.type}`}</Badge>{#each t.categories ?? [] as c (c)}<span class="cat">{c}</span>{/each}</span>
						<span class="desc muted">{t.description ?? ''}</span>
					</span>
				</button>
			</li>
		{:else}
			<li class="muted">No template matches.</li>
		{/each}
	</ul>
{/if}

<Modal bind:open title={selected?.title ?? ''} wide>
	{#if selected}
		{@const t = selected}
		<p>{t.description ?? ''}</p>
		<dl class="props">
			<dt>Type</dt>
			<dd>{APP_TEMPLATE_TYPES[t.type] ?? t.type}</dd>
			{#if t.image}<dt>Image</dt><dd class="mono">{t.image}</dd>{/if}
			{#if t.repository?.url}<dt>Repository</dt><dd class="mono wrap">{t.repository.url} · {t.repository.stackfile}</dd>{/if}
			{#if t.ports?.length}<dt>Ports</dt><dd class="mono">{t.ports.join(', ')}</dd>{/if}
			{#if t.volumes?.length}<dt>Volumes</dt><dd class="mono">{t.volumes.map((v) => v.container).join(', ')}</dd>{/if}
			{#if t.env?.length}<dt>Variables</dt><dd class="mono">{t.env.filter((e) => !e.preset).map((e) => e.name).join(', ')}</dd>{/if}
			{#if t.platform}<dt>Platform</dt><dd>{t.platform}</dd>{/if}
		</dl>
		{#if t.note}<pre class="note">{noteText(t.note)}</pre>{/if}
		<p class="muted">
			{t.type === 1
				? 'Opens the container form pre-filled with this template; review it, then create.'
				: t.type === 2
					? 'Opens the stack form in Swarm mode with the stack file from the repository; it needs a Swarm manager environment. Review it, then deploy.'
					: 'Opens the stack form with the stack file from the repository; review it, then deploy.'}
		</p>
	{/if}
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (open = false)}>Close</button>
		{#if selected}
			<button class="btn primary" type="button" disabled={busy} onclick={() => selected && deploy(selected)}>{busy ? 'Fetching the stack file…' : 'Deploy'}</button>
		{/if}
	{/snippet}
</Modal>

<style>
	.empty h2 {
		margin: 0 0 8px;
		font-size: 15px;
	}
	.empty p {
		margin: 0 0 6px;
	}
	.filters {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		margin-bottom: 12px;
	}
	.filters input {
		width: min(360px, 100%);
	}
	.gallery {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
		gap: 10px;
	}
	.tile {
		display: flex;
		gap: 12px;
		width: 100%;
		height: 100%;
		text-align: left;
		color: var(--fg);
		cursor: pointer;
	}
	.tile:hover {
		border-color: var(--accent);
	}
	.tile img,
	.ph {
		flex: none;
		width: 40px;
		height: 40px;
		object-fit: contain;
	}
	.ph {
		display: grid;
		place-items: center;
		border-radius: 8px;
		background: var(--bg-muted);
		font-weight: 700;
		font-size: 18px;
	}
	.text {
		display: grid;
		gap: 4px;
		min-width: 0;
	}
	.meta {
		display: flex;
		flex-wrap: wrap;
		gap: 4px 8px;
		align-items: center;
	}
	.cat {
		font-size: 12px;
		color: var(--fg-muted);
	}
	.desc {
		font-size: 12px;
		overflow: hidden;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
	}
	.note {
		white-space: pre-wrap;
		font-size: 12px;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		max-height: 200px;
		overflow: auto;
	}
	.wrap {
		overflow-wrap: anywhere;
	}
</style>
