<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import EnvVarsEditor from '#lib/components/EnvVarsEditor.svelte';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Stack, StackEnvVar } from '#lib/api/types.ts';
	import { stacks as stackApi } from '#lib/api/crane.ts';
	import { containerName, docker, type ContainerSummary } from '#lib/api/docker.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kindLabel } from '#lib/stores/environments.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { envProblems, isSettling, stackKind, stackStatus } from '#lib/stacks.ts';
	import { dateTime } from '#lib/format.ts';

	const id = $derived(Number(page.params.id));
	let stack = $state<Stack | null>(null);
	let error = $state<ApiError | null>(null);
	let file = $state('');
	let original = $state('');
	let valid = $state(true);
	let vars = $state<StackEnvVar[]>([]);
	let prune = $state(false);
	let pull = $state(false);
	let busy = $state<string | null>(null);
	let formError = $state<string | null>(null);
	let containers = $state<ContainerSummary[]>([]);

	const kind = $derived(stack ? stackKind(stack) : null);
	const env = $derived(stack ? envs.list.find((e) => e.id === stack!.EndpointId) : undefined);
	const dirty = $derived(file !== original || JSON.stringify(vars) !== JSON.stringify(stack?.Env ?? []));

	async function loadStack() {
		const r = await stackApi.get(id);
		if (r.ok) {
			const first = !stack;
			stack = r.data;
			error = null;
			if (first) vars = (r.data?.Env ?? []).map((v) => ({ ...v }));
			if (r.data && stackKind(r.data) === 'compose') void loadContainers(r.data);
		} else error = r.error;
	}

	async function loadFile() {
		const r = await stackApi.file(id);
		if (r.ok) file = original = r.data?.StackFileContent ?? '';
	}

	async function loadContainers(s: Stack) {
		const r = await docker(s.EndpointId).containers({ quiet: true });
		if (r.ok) containers = (r.data ?? []).filter((c) => c.Labels?.['com.docker.compose.project'] === s.Name);
	}

	onMount(() => {
		void loadStack();
		void loadFile();
		let t: ReturnType<typeof setTimeout>;
		const tick = () => {
			t = setTimeout(
				async () => {
					if (document.visibilityState === 'visible') await loadStack();
					tick();
				},
				stack && isSettling(stack) ? 1500 : 10_000
			);
		};
		tick();
		return () => clearTimeout(t);
	});

	async function redeploy() {
		if (!stack) return;
		formError = null;
		if (!valid) return void (formError = 'Fix the YAML errors first.');
		const cleanVars = vars.filter((v) => v.name.trim() || v.value).map((v) => ({ name: v.name.trim(), value: v.value }));
		if (kind === 'compose' && envProblems(cleanVars).length) return void (formError = envProblems(cleanVars)[0]!);
		busy = 'update';
		const r = await stackApi.update(stack.Id, stack.EndpointId, { StackFileContent: file, Env: cleanVars, Prune: prune, PullImage: pull });
		busy = null;
		if (!r.ok) return void (formError = r.error.text);
		original = file;
		if (r.data) stack = r.data;
		vars = cleanVars;
		toasts.success(`Stack ${stack.Name} updated.`);
		void loadStack();
	}

	async function startStop(action: 'start' | 'stop') {
		if (!stack) return;
		busy = action;
		const r = action === 'start' ? await stackApi.start(stack.Id, stack.EndpointId) : await stackApi.stop(stack.Id, stack.EndpointId);
		busy = null;
		if (r.ok) toasts.success(`Stack ${stack.Name}: ${action} done.`);
		void loadStack();
	}

	async function remove() {
		if (!stack) return;
		const ok = await confirmer.confirm({
			title: 'Delete stack',
			message:
				kind === 'kubernetes'
					? `Delete ${stack.Name}? Every object it applied in namespace ${stack.Namespace || 'default'} is deleted.`
					: `Delete ${stack.Name}? Its containers and networks are removed (named volumes are kept).`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		busy = 'delete';
		const r = await stackApi.remove(stack.Id, stack.EndpointId);
		busy = null;
		if (r.ok) {
			toasts.success(`Stack ${stack.Name} deleted.`);
			void goto('/stacks');
		}
	}

	function openPods() {
		if (!stack) return;
		envs.select(stack.EndpointId);
		kubeNs.set(stack.Namespace || 'default');
		void goto('/kubernetes/pods');
	}

	function openContainer(c: ContainerSummary) {
		if (!stack) return;
		envs.select(stack.EndpointId);
		void goto(`/docker/containers/${c.Id}`);
	}
</script>

<svelte:head><title>{stack?.Name ?? 'Stack'} · Stacks · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/stacks">Stacks</a> / {stack?.Name ?? id}
		{#if stack}
			{@const st = stackStatus(stack)}
			<Badge tone={st.tone}>{st.label}</Badge>
		{/if}
	</h1>
	{#if stack}
		<div class="btn-row">
			{#if kind === 'compose'}
				{#if stack.Status === 2}
					<button class="btn" type="button" disabled={!!busy || isSettling(stack)} onclick={() => startStop('start')}>{busy === 'start' ? 'Starting…' : 'Start'}</button>
				{:else}
					<button class="btn" type="button" disabled={!!busy || isSettling(stack)} onclick={() => startStop('stop')}>{busy === 'stop' ? 'Stopping…' : 'Stop'}</button>
				{/if}
			{:else if kind === 'kubernetes'}
				<button class="btn" type="button" onclick={openPods}>Pods</button>
			{/if}
			<button class="btn" type="button" disabled={!!busy || isSettling(stack)} onclick={remove}>{busy === 'delete' ? 'Deleting…' : 'Delete'}</button>
		</div>
	{/if}
</div>

{#if error}<ErrorState {error} onretry={loadStack} />{/if}

{#if stack}
	<section class="card meta">
		<dl class="props">
			<dt>Type</dt>
			<dd>{kind}</dd>
			<dt>Environment</dt>
			<dd>{env ? `${env.name} (${kindLabel(env.kind)})` : `#${stack.EndpointId}`}</dd>
			{#if kind === 'kubernetes'}<dt>Namespace</dt><dd>{stack.Namespace || 'default'}</dd>{/if}
			<dt>Created</dt>
			<dd>{dateTime(stack.CreationDate)}{stack.CreatedBy ? ` by ${stack.CreatedBy}` : ''}</dd>
			{#if stack.UpdateDate}<dt>Updated</dt><dd>{dateTime(stack.UpdateDate)}{stack.UpdatedBy ? ` by ${stack.UpdatedBy}` : ''}</dd>{/if}
			{#if kind === 'compose'}
				<dt>Containers</dt>
				<dd>
					{#each containers as c (c.Id)}
						<button type="button" class="link" onclick={() => openContainer(c)}>{containerName(c)}</button> <span class="muted">({c.State})</span>
					{:else}<span class="muted">none</span>{/each}
				</dd>
			{/if}
		</dl>
		{#if isSettling(stack)}<p class="muted" role="status">Deploying… this page refreshes until it finishes.</p>{/if}
		{#if stack.Status === 4}<p class="form-error">The last deployment failed. Check the file and redeploy; the activity log has the error.</p>{/if}
	</section>

	<section class="card">
		<h2>{kind === 'kubernetes' ? 'Manifests' : 'Compose file'}</h2>
		<YamlEditor bind:value={file} bind:valid label="Stack file" height="460px" />
		{#if kind === 'compose'}
			<h2>Environment variables</h2>
			<EnvVarsEditor bind:vars />
		{/if}
		<div class="options">
			<label class="inline"><input type="checkbox" bind:checked={prune} /> Prune ({kind === 'kubernetes' ? 'delete objects removed from the manifests' : 'remove services no longer in the file'})</label>
			{#if kind === 'compose'}<label class="inline"><input type="checkbox" bind:checked={pull} /> Pull images again</label>{/if}
		</div>
		{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
		<div class="btn-row">
			<button class="btn primary" type="button" disabled={!!busy || isSettling(stack)} onclick={redeploy}>{busy === 'update' ? 'Deploying…' : dirty ? 'Update and redeploy' : 'Redeploy'}</button>
			{#if dirty}<button class="btn" type="button" onclick={() => ((file = original), (vars = (stack?.Env ?? []).map((v) => ({ ...v }))))}>Discard changes</button>{/if}
		</div>
	</section>
{/if}

<style>
	h1 {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
	}
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	section {
		margin-bottom: 16px;
	}
	h2 {
		margin: 12px 0 8px;
		font-size: 15px;
	}
	h2:first-child {
		margin-top: 0;
	}
	.meta p {
		margin: 10px 0 0;
	}
	.options {
		display: flex;
		flex-wrap: wrap;
		gap: 16px;
		margin: 12px 0;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		cursor: pointer;
	}
</style>
