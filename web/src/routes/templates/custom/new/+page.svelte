<script lang="ts">
	import { goto } from '$app/navigation';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import Fields from '../Fields.svelte';
	import { customTemplates, type CustomTemplateFields } from '#lib/api/templates.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { COMPOSE_TEMPLATE, KUBE_TEMPLATE } from '#lib/stacks.ts';
	import { DEFAULT_COMPOSE_PATH, DEFAULT_REFERENCE } from '#lib/git-stacks.ts';
	import { normalizeVariables, variableDefinitionProblems } from '#lib/templates.ts';

	type Source = 'editor' | 'upload' | 'repository';
	let source = $state<Source>('editor');
	let fields = $state<CustomTemplateFields>({ Title: '', Description: '', Note: '', Logo: '', Platform: 1, Type: 2, Variables: [] });
	let file = $state(COMPOSE_TEMPLATE);
	let upload = $state<FileList | null>(null);
	let git = $state({ url: '', reference: DEFAULT_REFERENCE, path: DEFAULT_COMPOSE_PATH, auth: false, username: '', password: '', skipTls: false });
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Swap the sample file with the type while it is untouched.
	$effect(() => {
		const kube = fields.Type === 3;
		if (file === COMPOSE_TEMPLATE || file === KUBE_TEMPLATE || !file.trim()) file = kube ? KUBE_TEMPLATE : COMPOSE_TEMPLATE;
	});

	function problem(): string | null {
		if (!fields.Title.trim()) return 'Give the template a title.';
		if (!fields.Description.trim()) return 'Give the template a description.';
		if (fields.Logo.trim() && !/^https?:\/\/\S+$/.test(fields.Logo.trim())) return 'The logo must be an http(s) URL.';
		const v = variableDefinitionProblems(fields.Variables);
		if (v.length) return v[0]!;
		if (source === 'editor' && !file.trim()) return 'The file is empty.';
		if (source === 'upload' && !upload?.[0]) return 'Choose a file to upload.';
		if (source === 'repository') {
			if (!/^https?:\/\/\S+$/.test(git.url.trim())) return 'The repository URL must start with http:// or https://.';
			if (!git.path.trim()) return 'Give the path of the file in the repository.';
			if (git.auth && !git.password) return 'Give the password or token.';
		}
		return null;
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		error = problem();
		if (error) return;
		const body: CustomTemplateFields = {
			...fields,
			Title: fields.Title.trim(),
			Description: fields.Description.trim(),
			Logo: fields.Logo.trim(),
			Variables: normalizeVariables(fields.Variables.map((v) => ({ ...v, name: v.name.trim() })))
		};
		busy = true;
		const r =
			source === 'editor'
				? await customTemplates.createString(body, file)
				: source === 'upload'
					? await customTemplates.createFile(body, upload![0]!)
					: await customTemplates.createRepository(body, {
							RepositoryURL: git.url.trim(),
							RepositoryReferenceName: git.reference.trim(),
							RepositoryAuthentication: git.auth,
							RepositoryUsername: git.auth ? git.username : '',
							RepositoryPassword: git.auth ? git.password : '',
							ComposeFilePathInRepository: git.path.trim(),
							TLSSkipVerify: git.skipTls
						});
		busy = false;
		if (!r.ok) return void (error = r.error.text);
		toasts.success(`Template ${body.Title} created.`);
		void goto(r.data ? `/templates/custom/${r.data.Id}` : '/templates/custom');
	}
</script>

<svelte:head><title>Add custom template · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/templates/custom">Custom templates</a> / Add</h1>
</div>

<form class="form card" onsubmit={save}>
	<Fields bind:fields />
	<fieldset class="source">
		<legend class="label">Source</legend>
		<label class="inline"><input type="radio" name="source" value="editor" bind:group={source} /> Web editor</label>
		<label class="inline"><input type="radio" name="source" value="upload" bind:group={source} /> Upload</label>
		<label class="inline"><input type="radio" name="source" value="repository" bind:group={source} /> Git repository</label>
	</fieldset>
	{#if source === 'editor'}
		<div>
			<p class="label">{fields.Type === 3 ? 'Manifests' : 'Compose file'}</p>
			<CodeEditor bind:value={file} label="Template file" height="380px" />
		</div>
	{:else if source === 'upload'}
		<label>File <input class="input" type="file" accept=".yml,.yaml,.json,text/yaml" bind:files={upload} /></label>
	{:else}
		<div class="grid">
			<label class="wide">Repository URL <input class="input mono" bind:value={git.url} placeholder="https://github.com/org/repo.git" /></label>
			<label>Reference <span class="hint">Branch or tag.</span> <input class="input mono" bind:value={git.reference} /></label>
			<label>File path <span class="hint">Relative to the repository root.</span> <input class="input mono" bind:value={git.path} /></label>
		</div>
		<div class="checks">
			<label class="inline"><input type="checkbox" bind:checked={git.auth} /> Authentication</label>
			<label class="inline"><input type="checkbox" bind:checked={git.skipTls} /> Skip TLS verification</label>
		</div>
		{#if git.auth}
			<div class="grid">
				<label>Username <input class="input" autocomplete="off" bind:value={git.username} /></label>
				<label>Password or token <input class="input" type="password" autocomplete="new-password" bind:value={git.password} /></label>
			</div>
		{/if}
	{/if}
	{#if error}<p class="form-error" role="alert">{error}</p>{/if}
	<div class="btn-row">
		<button class="btn primary" type="submit" disabled={busy}>{busy ? 'Saving…' : 'Create template'}</button>
		<a class="btn" href="/templates/custom">Cancel</a>
	</div>
</form>

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
	}
	.source,
	.checks {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
	}
	.source legend {
		float: left;
		margin-right: 8px;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
</style>
