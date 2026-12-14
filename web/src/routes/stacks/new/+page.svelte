<script lang="ts">
	import { goto } from '$app/navigation';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import EnvVarsEditor from '#lib/components/EnvVarsEditor.svelte';
	import { stacks as stackApi } from '#lib/api/crane.ts';
	import { kube } from '#lib/api/kube.ts';
	import type { StackEnvVar } from '#lib/api/types.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily, kindLabel } from '#lib/stores/environments.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { COMPOSE_TEMPLATE, envProblems, KUBE_TEMPLATE, stackNameProblem } from '#lib/stacks.ts';
	import { DEFAULT_COMPOSE_PATH, emptyGitForm, gitFormProblem, newWebhookId, repositoryPayload, webhookUrl } from '#lib/git-stacks.ts';

	type Source = 'editor' | 'repository';
	let source = $state<Source>('editor');
	let git = $state(emptyGitForm());

	// Compose through an agent is not supported yet (the server refuses it).
	const deployable = (e: { kind: string }) => envFamily(e.kind) !== 'other' && e.kind !== 'docker_agent';
	const candidates = $derived(envs.list.filter(deployable));
	let envId = $state<number | null>(envs.selected && deployable(envs.selected) ? envs.selected.id : null);
	const env = $derived(envs.list.find((e) => e.id === envId) ?? null);
	const family = $derived(env ? envFamily(env.kind) : null);

	let name = $state('');
	let namespace = $state('default');
	let namespaces = $state<string[]>([]);
	let file = $state(COMPOSE_TEMPLATE);
	let valid = $state(true);
	let vars = $state<StackEnvVar[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Default the environment once the list arrives; swap the template with the kind.
	$effect(() => {
		if (envId == null && candidates.length) envId = candidates[0]!.id;
	});
	let lastFamily: string | null = null;
	$effect(() => {
		const f = family;
		if (f && f !== lastFamily) {
			if (file === COMPOSE_TEMPLATE || file === KUBE_TEMPLATE || !file.trim()) file = f === 'kubernetes' ? KUBE_TEMPLATE : COMPOSE_TEMPLATE;
			if (f === 'kubernetes' && git.path === DEFAULT_COMPOSE_PATH) git.path = '';
			else if (f === 'docker' && !git.path.trim()) git.path = DEFAULT_COMPOSE_PATH;
			lastFamily = f;
		}
	});
	$effect(() => {
		const id = envId;
		if (id == null || family !== 'kubernetes') return;
		void kube(id)
			.namespaces({ quiet: true })
			.then((r) => {
				if (r.ok && id === envId) namespaces = (r.data?.items ?? []).map((n) => n.metadata.name).sort();
			});
	});

	async function deploy(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		if (!env || !family) return void (error = 'Choose an environment.');
		const problem = stackNameProblem(name.trim());
		if (problem) return void (error = problem);
		if (source === 'editor' && !valid) return void (error = 'Fix the YAML errors first.');
		if (source === 'repository') {
			const p = gitFormProblem(git, true);
			if (p) return void (error = p);
		}
		const cleanVars = vars.filter((v) => v.name.trim() || v.value);
		if (family === 'docker' && envProblems(cleanVars).length) return void (error = envProblems(cleanVars)[0]!);
		const env_ = cleanVars.map((v) => ({ name: v.name.trim(), value: v.value }));
		busy = true;
		const r =
			source === 'repository' && family !== 'other'
				? await stackApi.createRepository(env.id, family, repositoryPayload(family, git, name.trim(), { namespace, env: env_ }))
				: family === 'kubernetes'
					? await stackApi.createKube(env.id, name.trim(), namespace.trim() || 'default', file)
					: await stackApi.createCompose(env.id, name.trim(), file, env_);
		busy = false;
		if (!r.ok) return void (error = r.error.text);
		toasts.success(family === 'kubernetes' ? `Stack ${name.trim()} deployed.` : `Stack ${name.trim()} is deploying…`);
		if (r.data?.Id != null) void goto(`/stacks/${r.data.Id}`);
		else void goto('/stacks');
	}
</script>

<svelte:head><title>Add stack · container-crane</title></svelte:head>

<div class="page-header">
	<h1><a class="crumb" href="/stacks">Stacks</a> / Add</h1>
</div>

<form class="form card" onsubmit={deploy}>
	<div class="grid">
		<label
			>Environment
			<select class="input" bind:value={envId} required>
				{#each candidates as e (e.id)}<option value={e.id}>{e.name} ({kindLabel(e.kind)})</option>{/each}
			</select>
		</label>
		<label>Name <input class="input mono" required bind:value={name} placeholder="my-app" /></label>
		{#if family === 'kubernetes'}
			<label
				>Namespace
				<input class="input mono" list="stack-namespaces" bind:value={namespace} />
				<datalist id="stack-namespaces">{#each namespaces as ns (ns)}<option value={ns}></option>{/each}</datalist>
			</label>
		{/if}
	</div>
	<fieldset class="source">
		<legend class="label">Source</legend>
		<label class="inline"><input type="radio" name="source" value="editor" bind:group={source} /> Web editor</label>
		<label class="inline"><input type="radio" name="source" value="repository" bind:group={source} /> Git repository</label>
	</fieldset>
	{#if source === 'editor'}
		<div>
			<p class="label">{family === 'kubernetes' ? 'Manifests (multi-document YAML, applied server-side)' : 'Compose file'}</p>
			<YamlEditor bind:value={file} bind:valid label={family === 'kubernetes' ? 'Kubernetes manifests' : 'Compose file'} height="420px" />
		</div>
	{:else}
		<div class="grid">
			<label class="wide"
				>Repository URL <span class="hint">http:// or https:// only.</span>
				<input class="input mono" required bind:value={git.url} placeholder="https://github.com/org/repo.git" />
			</label>
			<label
				>Reference <span class="hint">Branch or tag, e.g. refs/heads/main.</span>
				<input class="input mono" bind:value={git.reference} />
			</label>
			<label
				>{family === 'kubernetes' ? 'Manifest path' : 'Compose path'} <span class="hint">Relative to the repository root.</span>
				<input class="input mono" required bind:value={git.path} placeholder={family === 'kubernetes' ? 'k8s/app.yaml' : DEFAULT_COMPOSE_PATH} />
			</label>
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
		<fieldset class="group">
			<legend class="label">Automatic updates</legend>
			<div class="checks">
				<label class="inline"><input type="checkbox" bind:checked={git.polling} /> Poll the repository every</label>
				<input class="input mono interval" aria-label="Polling interval" disabled={!git.polling} bind:value={git.interval} placeholder="5m" />
			</div>
			<label class="inline"
				><input type="checkbox" checked={!!git.webhook} onchange={(e) => (git.webhook = e.currentTarget.checked ? newWebhookId() : '')} /> Webhook (redeploy when the git host calls it)</label
			>
			{#if git.webhook}
				<p class="hint">Configure your git host to POST to <code class="mono">{webhookUrl(location.origin, git.webhook)}</code> (shown again on the stack page).</p>
			{/if}
			{#if family === 'docker' && (git.polling || git.webhook)}
				<label class="inline"><input type="checkbox" bind:checked={git.forcePull} /> Pull images again on every update</label>
			{/if}
		</fieldset>
	{/if}
	{#if family === 'docker'}
		<div>
			<p class="label">Environment variables</p>
			<EnvVarsEditor bind:vars />
		</div>
	{/if}
	{#if error}<p class="form-error" role="alert">{error}</p>{/if}
	<div class="btn-row">
		<button class="btn primary" type="submit" disabled={busy || !env}>{busy ? 'Deploying…' : 'Deploy'}</button>
		<a class="btn" href="/stacks">Cancel</a>
	</div>
</form>

<style>
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.label {
		margin: 0 0 6px;
		font-weight: 600;
		font-size: 13px;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
	}
	.source {
		display: flex;
		flex-wrap: wrap;
		gap: 6px 16px;
	}
	.source legend {
		float: left;
		margin-right: 8px;
	}
	.group {
		display: grid;
		gap: 8px;
	}
	.checks {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px 16px;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	.interval {
		width: 90px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.hint code {
		overflow-wrap: anywhere;
	}
</style>
