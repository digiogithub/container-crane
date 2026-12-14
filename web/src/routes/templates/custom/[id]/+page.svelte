<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import AccessControl from '#lib/components/AccessControl.svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import Fields from '../Fields.svelte';
	import DeployDialog from '../DeployDialog.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { customTemplates, type CustomTemplate, type CustomTemplateFields } from '#lib/api/templates.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { RC_CUSTOM_TEMPLATE } from '#lib/ownership.ts';
	import { customTypeLabel, normalizeVariables, variableDefinitionProblems } from '#lib/templates.ts';
	import { shortCommit } from '#lib/git-stacks.ts';

	const id = $derived(Number(page.params.id));
	let tpl = $state<CustomTemplate | null>(null);
	let error = $state<ApiError | null>(null);
	let file = $state('');
	let original = $state('');
	let fields = $state<CustomTemplateFields>({ Title: '', Description: '', Note: '', Logo: '', Platform: 1, Type: 2, Variables: [] });
	let git = $state({ url: '', reference: '', path: '', auth: false, username: '', password: '', skipTls: false });
	let editing = $state(false);
	let formError = $state<string | null>(null);
	let busy = $state<string | null>(null);
	let deploying = $state<CustomTemplate | null>(null);

	const canEdit = $derived(!!tpl && (session.isAdmin || tpl.CreatedByUserId === session.user?.Id));

	function reset(t: CustomTemplate) {
		fields = {
			Title: t.Title,
			Description: t.Description,
			Note: t.Note,
			Logo: t.Logo,
			Platform: t.Platform,
			Type: t.Type,
			Variables: normalizeVariables(t.Variables)
		};
		const g = t.GitConfig;
		git = { url: g?.URL ?? '', reference: g?.ReferenceName ?? '', path: g?.ConfigFilePath ?? '', auth: !!g?.Authentication, username: g?.Authentication?.Username ?? '', password: '', skipTls: !!g?.TLSSkipVerify };
		formError = null;
	}

	async function load() {
		const r = await customTemplates.get(id);
		if (!r.ok) return void (error = r.error);
		error = null;
		tpl = r.data;
		if (r.data && !editing) reset(r.data);
	}

	async function loadFile() {
		const r = await customTemplates.file(id);
		if (r.ok) file = original = r.data?.FileContent ?? '';
	}

	onMount(() => {
		void load();
		void loadFile();
	});

	async function save(e: SubmitEvent) {
		e.preventDefault();
		if (!tpl) return;
		formError = variableDefinitionProblems(fields.Variables)[0] ?? null;
		if (!formError && (!fields.Title.trim() || !fields.Description.trim())) formError = 'Title and description are required.';
		if (!formError && tpl.GitConfig && !git.path.trim()) formError = 'Give the path of the file in the repository.';
		if (!formError && !tpl.GitConfig && !file.trim()) formError = 'The file is empty.';
		if (formError) return;
		const body = { ...fields, Title: fields.Title.trim(), Description: fields.Description.trim(), Logo: fields.Logo.trim(), Variables: normalizeVariables(fields.Variables) };
		busy = 'save';
		const r = tpl.GitConfig
			? await customTemplates.update(tpl.Id, {
					...body,
					RepositoryURL: git.url.trim(),
					RepositoryReferenceName: git.reference.trim(),
					RepositoryAuthentication: git.auth,
					RepositoryUsername: git.auth ? git.username : '',
					RepositoryPassword: git.auth ? git.password : '',
					ComposeFilePathInRepository: git.path.trim(),
					TLSSkipVerify: git.skipTls
				})
			: await customTemplates.update(tpl.Id, { ...body, FileContent: file });
		busy = null;
		if (!r.ok) return void (formError = r.error.text);
		tpl = r.data;
		editing = false;
		if (r.data) reset(r.data);
		toasts.success('Template saved.');
		void loadFile();
	}

	async function gitFetch() {
		if (!tpl) return;
		busy = 'fetch';
		const r = await customTemplates.gitFetch(tpl.Id);
		busy = null;
		if (!r.ok) return;
		file = original = r.data?.FileContent ?? '';
		toasts.success('Fetched the file from the repository again.');
		void load();
	}

	async function remove() {
		if (!tpl) return;
		if (!(await confirmer.confirm({ title: 'Delete template', message: `Delete the custom template ${tpl.Title}? Stacks deployed from it are not affected.`, confirmLabel: 'Delete', danger: true }))) return;
		const r = await customTemplates.remove(tpl.Id);
		if (r.ok) {
			toasts.success(`Template ${tpl.Title} deleted.`);
			void goto('/templates/custom');
		}
	}
</script>

<svelte:head><title>{tpl?.Title ?? 'Template'} · Custom templates · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/templates/custom">Custom templates</a> / {tpl?.Title ?? id}</h1>
	{#if tpl}
		<div class="btn-row">
			<button class="btn primary" type="button" disabled={tpl.Type === 1} title={tpl.Type === 1 ? 'Swarm is not supported yet' : ''} onclick={() => (deploying = tpl)}>Deploy</button>
			{#if canEdit}
				{#if tpl.GitConfig}<button class="btn" type="button" disabled={!!busy} onclick={gitFetch}>{busy === 'fetch' ? 'Fetching…' : 'Fetch from git'}</button>{/if}
				{#if !editing}<button class="btn" type="button" onclick={() => (tpl && reset(tpl), (editing = true))}>Edit</button>{/if}
				<button class="btn" type="button" onclick={remove}>Delete</button>
			{/if}
		</div>
	{/if}
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}

{#if tpl}
	{#if !editing}
		<section class="card">
			<p>{tpl.Description}</p>
			<dl class="props">
				<dt>Type</dt>
				<dd>{customTypeLabel(tpl.Type)}{tpl.Type === 1 ? ' (cannot be deployed yet)' : ''}</dd>
				<dt>Platform</dt>
				<dd>{tpl.Platform === 2 ? 'Windows' : 'Linux'}</dd>
				{#if tpl.GitConfig}
					<dt>Repository</dt>
					<dd class="mono wrap">{tpl.GitConfig.URL}</dd>
					<dt>Reference</dt>
					<dd class="mono">{tpl.GitConfig.ReferenceName || 'default branch'}</dd>
					<dt>File</dt>
					<dd class="mono">{tpl.GitConfig.ConfigFilePath}</dd>
					{#if tpl.GitConfig.ConfigHash}<dt>Commit</dt><dd class="mono" title={tpl.GitConfig.ConfigHash}>{shortCommit(tpl.GitConfig.ConfigHash)}</dd>{/if}
				{/if}
				{#if normalizeVariables(tpl.Variables).length}
					<dt>Variables</dt>
					<dd class="mono">{normalizeVariables(tpl.Variables).map((v) => v.name).join(', ')}</dd>
				{/if}
			</dl>
			{#if tpl.Note}<pre class="note">{tpl.Note}</pre>{/if}
		</section>

		<AccessControl control={tpl.ResourceControl} resourceId={String(tpl.Id)} type={RC_CUSTOM_TEMPLATE} noun="template" onsaved={() => load()} />

		<section class="card">
			<h2>File {#if tpl.GitConfig}<span class="muted small">from the repository, read-only</span>{/if}</h2>
			<CodeEditor value={file} readonly label="Template file (read-only)" height="420px" />
		</section>
	{:else}
		<form class="form card" onsubmit={save}>
			<Fields bind:fields lockType />
			{#if tpl.GitConfig}
				<div class="grid">
					<label class="wide">Repository URL <input class="input mono" bind:value={git.url} /></label>
					<label>Reference <input class="input mono" bind:value={git.reference} /></label>
					<label>File path <input class="input mono" bind:value={git.path} /></label>
				</div>
				<div class="checks">
					<label class="inline"><input type="checkbox" bind:checked={git.auth} /> Authentication</label>
					<label class="inline"><input type="checkbox" bind:checked={git.skipTls} /> Skip TLS verification</label>
				</div>
				{#if git.auth}
					<div class="grid">
						<label>Username <input class="input" autocomplete="off" bind:value={git.username} /></label>
						<label
							>Password or token {#if tpl.GitConfig.Authentication}<span class="hint">Leave empty to keep the stored one.</span>{/if}
							<input class="input" type="password" autocomplete="new-password" bind:value={git.password} />
						</label>
					</div>
				{/if}
				<p class="hint">Saving fetches the repository again.</p>
			{:else}
				<div>
					<p class="label">{tpl.Type === 3 ? 'Manifests' : 'Compose file'}</p>
					<CodeEditor bind:value={file} label="Template file" height="380px" />
				</div>
			{/if}
			{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
			<div class="btn-row">
				<button class="btn primary" type="submit" disabled={!!busy}>{busy === 'save' ? 'Saving…' : 'Save'}</button>
				<button class="btn" type="button" onclick={() => ((editing = false), (file = original), tpl && reset(tpl))}>Cancel</button>
			</div>
		</form>
	{/if}
{:else if !error}
	<p class="muted">Loading template…</p>
{/if}

<DeployDialog bind:template={deploying} />

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	section {
		margin-bottom: 16px;
	}
	section > p:first-child {
		margin-top: 0;
	}
	h2 {
		margin: 0 0 8px;
		font-size: 15px;
	}
	.small {
		font-size: 12px;
		font-weight: normal;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	.note {
		white-space: pre-wrap;
		font-size: 12px;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		margin: 12px 0 0;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.checks {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
	}
	.wrap {
		overflow-wrap: anywhere;
	}
</style>
