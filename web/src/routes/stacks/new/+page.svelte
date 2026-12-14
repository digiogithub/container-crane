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

	const candidates = $derived(envs.list.filter((e) => envFamily(e.kind) !== 'other'));
	let envId = $state<number | null>(envs.selected && envFamily(envs.selected.kind) !== 'other' ? envs.selected.id : null);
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
		if (!valid) return void (error = 'Fix the YAML errors first.');
		const cleanVars = vars.filter((v) => v.name.trim() || v.value);
		if (family === 'docker' && envProblems(cleanVars).length) return void (error = envProblems(cleanVars)[0]!);
		busy = true;
		const r =
			family === 'kubernetes'
				? await stackApi.createKube(env.id, name.trim(), namespace.trim() || 'default', file)
				: await stackApi.createCompose(
						env.id,
						name.trim(),
						file,
						cleanVars.map((v) => ({ name: v.name.trim(), value: v.value }))
					);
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
	<div>
		<p class="label">{family === 'kubernetes' ? 'Manifests (multi-document YAML, applied server-side)' : 'Compose file'}</p>
		<YamlEditor bind:value={file} bind:valid label={family === 'kubernetes' ? 'Kubernetes manifests' : 'Compose file'} height="420px" />
	</div>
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
</style>
