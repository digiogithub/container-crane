<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import { registries as registryApi } from '#lib/api/crane.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Registry, RegistryManifest } from '#lib/api/types.ts';
	import { bytes, dateTime } from '#lib/format.ts';
	import { imageReference, sortTags } from '#lib/registries.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';

	// Repositories, tags and manifest details of one stored registry (administrators).
	const id = Number(page.url.searchParams.get('id'));

	let registry = $state<Registry | null>(null);
	let error = $state<ApiError | null>(null);
	let repos = $state<string[]>([]);
	let next = $state<string | undefined>(undefined);
	/** The registry does not list repositories: open them by name. */
	let noCatalog = $state<string | null>(null);
	let repoFilter = $state('');
	let typed = $state('');
	let repo = $state<string | null>(null);
	let tags = $state<string[]>([]);
	let tagsTruncated = $state(false);
	let tagsError = $state<string | null>(null);
	let tagFilter = $state('');
	let tag = $state<string | null>(null);
	let manifest = $state<RegistryManifest | null>(null);
	let manifestError = $state<string | null>(null);
	let busy = $state<string | null>(null);

	const shownRepos = $derived(repos.filter((r) => r.includes(repoFilter.trim().toLowerCase())));
	const shownTags = $derived(tags.filter((t) => t.toLowerCase().includes(tagFilter.trim().toLowerCase())));

	async function loadCatalog(more = false) {
		busy = 'catalog';
		const r = await registryApi.catalog(id, more ? next : undefined);
		busy = null;
		if (!r.ok) {
			if (r.error.status === 409) noCatalog = r.error.text;
			else error = r.error;
			return;
		}
		repos = more ? [...repos, ...(r.data?.repositories ?? [])] : (r.data?.repositories ?? []);
		next = r.data?.next;
	}

	onMount(() => {
		void (async () => {
			const r = await registryApi.get(id);
			if (!r.ok) return void (error = r.error);
			registry = r.data;
			await loadCatalog();
		})();
	});

	async function openRepo(name: string) {
		repo = name.trim().toLowerCase();
		tag = null;
		manifest = null;
		tags = [];
		tagFilter = '';
		tagsError = null;
		busy = 'tags';
		const r = await registryApi.tags(id, repo);
		busy = null;
		if (!r.ok) return void (tagsError = r.error.text);
		tags = sortTags(r.data?.tags ?? []);
		tagsTruncated = !!r.data?.truncated;
	}

	async function openTag(t: string) {
		if (!repo) return;
		tag = t;
		manifest = null;
		manifestError = null;
		busy = 'manifest';
		const r = await registryApi.manifest(id, repo, t);
		busy = null;
		if (tag !== t) return;
		if (!r.ok) return void (manifestError = r.error.text);
		manifest = r.data;
	}

	async function copy(text: string, what: string) {
		try {
			await navigator.clipboard.writeText(text);
			toasts.success(`${what} copied.`);
		} catch {
			toasts.error('The clipboard is not available.');
		}
	}

	async function remove() {
		if (!repo || !tag || !manifest) return;
		const sharing = manifest.digest;
		const ok = await confirmer.confirm({
			title: 'Delete tag',
			message: `Delete ${repo}:${tag} from ${registry?.Name}? The registry deletes the manifest ${sharing.slice(0, 19)}…, so every tag pointing to the same digest goes too. Its layers are freed by the registry's garbage collection.`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		busy = 'delete';
		const r = await registryApi.deleteManifest(id, repo, tag);
		busy = null;
		if (!r.ok) return;
		toasts.success(`${repo}:${tag} deleted.`);
		await openRepo(repo);
	}
</script>

<svelte:head><title>{registry ? `${registry.Name} · Registries` : 'Registry'} · container-crane</title></svelte:head>

<p class="crumbs"><a href="/settings?tab=registries">Registries</a> / {registry?.Name ?? '…'}</p>
<h1>Browse {registry?.Name ?? 'registry'}{#if registry}<span class="muted mono addr">{registry.URL}</span>{/if}</h1>

{#if error}
	<ErrorState {error} />
{:else}
	<div class="cols">
		<section class="card">
			<h2>Repositories</h2>
			{#if noCatalog}
				<p class="hint">{noCatalog}. Type a repository name, e.g. <code class="mono">library/nginx</code>.</p>
			{:else}
				<input class="input" type="search" placeholder="Filter repositories" aria-label="Filter repositories" bind:value={repoFilter} />
			{/if}
			<form
				class="open"
				onsubmit={(e) => {
					e.preventDefault();
					if (typed.trim()) void openRepo(typed);
				}}
			>
				<input class="input mono" placeholder="Open by name" aria-label="Repository name" spellcheck="false" bind:value={typed} />
				<button class="btn small" type="submit">Open</button>
			</form>
			<ul class="list" aria-busy={busy === 'catalog'}>
				{#each shownRepos as r (r)}
					<li><button type="button" class:active={r === repo} onclick={() => openRepo(r)}>{r}</button></li>
				{:else}
					{#if !noCatalog && busy !== 'catalog'}<li class="muted">No repositories.</li>{/if}
				{/each}
			</ul>
			{#if next}<button class="btn small" type="button" disabled={busy === 'catalog'} onclick={() => loadCatalog(true)}>Load more</button>{/if}
		</section>

		<section class="card">
			<h2>{repo ? `Tags of ${repo}` : 'Tags'}</h2>
			{#if !repo}
				<p class="muted">Choose a repository.</p>
			{:else if tagsError}
				<p class="form-error" role="alert">{tagsError}</p>
			{:else}
				<input class="input" type="search" placeholder="Filter tags" aria-label="Filter tags" bind:value={tagFilter} />
				<ul class="list" aria-busy={busy === 'tags'}>
					{#each shownTags as t (t)}
						<li><button type="button" class="mono" class:active={t === tag} onclick={() => openTag(t)}>{t}</button></li>
					{:else}
						{#if busy !== 'tags'}<li class="muted">No tags.</li>{/if}
					{/each}
				</ul>
				{#if tagsTruncated}<p class="hint">Only the first tags are listed.</p>{/if}
			{/if}
		</section>

		<section class="card">
			<h2>{tag ? `${repo}:${tag}` : 'Details'}</h2>
			{#if !tag}
				<p class="muted">Choose a tag.</p>
			{:else if manifestError}
				<p class="form-error" role="alert">{manifestError}</p>
			{:else if !manifest}
				<p class="muted" aria-busy="true">Loading…</p>
			{:else}
				{@const ref = imageReference(registry?.URL ?? '', repo ?? '', tag)}
				<dl class="details">
					<dt>Pull</dt>
					<dd class="row"><code class="mono wrap">{ref}</code><button class="btn small" type="button" onclick={() => copy(ref, 'Image reference')}>Copy</button></dd>
					<dt>Digest</dt>
					<dd class="row"><code class="mono wrap">{manifest.digest}</code><button class="btn small" type="button" onclick={() => copy(manifest!.digest, 'Digest')}>Copy</button></dd>
					<dt>Type</dt>
					<dd>{manifest.kind === 'index' ? 'Multi-platform index' : 'Image'} <span class="muted mono">{manifest.mediaType}</span></dd>
					{#if manifest.kind === 'image'}
						{#if manifest.created}<dt>Created</dt><dd>{dateTime(manifest.created)}</dd>{/if}
						{#if manifest.os}<dt>Platform</dt><dd class="mono">{manifest.os}/{manifest.architecture}</dd>{/if}
						<dt>Layers</dt>
						<dd>{manifest.layers} · {bytes(manifest.layersSize)} compressed</dd>
					{/if}
				</dl>
				{#if manifest.kind === 'index'}
					<table class="simple">
						<thead><tr><th>Platform</th><th>Digest</th><th>Manifest size</th></tr></thead>
						<tbody>
							{#each manifest.platforms as p (p.digest)}
								<tr>
									<td class="mono">{p.os}/{p.architecture}{p.variant ? `/${p.variant}` : ''}</td>
									<td class="mono" title={p.digest}>{p.digest.slice(7, 19)}</td>
									<td>{bytes(p.size)}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
				<div class="btn-row">
					<button class="btn danger" type="button" disabled={busy === 'delete'} onclick={remove}>{busy === 'delete' ? 'Deleting…' : 'Delete tag'}</button>
					<Badge tone="muted">registries may refuse deletes</Badge>
				</div>
			{/if}
		</section>
	</div>
{/if}

<style>
	.crumbs {
		margin: 0 0 4px;
	}
	.addr {
		font-size: 0.8em;
		margin-left: 12px;
		font-weight: normal;
	}
	.cols {
		display: grid;
		grid-template-columns: minmax(220px, 1fr) minmax(180px, 0.8fr) minmax(320px, 1.6fr);
		gap: 16px;
		align-items: start;
	}
	@media (max-width: 1000px) {
		.cols {
			grid-template-columns: 1fr;
		}
	}
	.open {
		display: flex;
		gap: 8px;
		margin: 8px 0;
	}
	.list {
		list-style: none;
		margin: 8px 0;
		padding: 0;
		max-height: 60vh;
		overflow: auto;
	}
	.list button {
		width: 100%;
		text-align: left;
		background: none;
		border: 0;
		padding: 4px 8px;
		border-radius: 4px;
		color: inherit;
		cursor: pointer;
	}
	.list button:hover,
	.list button:focus-visible {
		background: var(--surface-2, rgba(127, 127, 127, 0.12));
	}
	.list button.active {
		background: var(--accent-soft, rgba(45, 212, 191, 0.18));
	}
	.details {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 6px 12px;
	}
	.details dd {
		margin: 0;
	}
	.row {
		display: flex;
		gap: 8px;
		align-items: center;
	}
	.wrap {
		word-break: break-all;
	}
</style>
