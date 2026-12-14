<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import EnvVarsEditor from '#lib/components/EnvVarsEditor.svelte';
	import YamlEditor from '#lib/editor/YamlEditor.svelte';
	import CodeEditor from '#lib/editor/CodeEditor.svelte';
	import AccessControl from '#lib/components/AccessControl.svelte';
	import { RC_STACK, stackResourceId } from '#lib/ownership.ts';
	import type { ApiError } from '#lib/api/client.ts';
	import type { Stack, StackEnvVar } from '#lib/api/types.ts';
	import { stacks as stackApi } from '#lib/api/crane.ts';
	import { containerName, docker, type ContainerSummary } from '#lib/api/docker.ts';
	import { swarm, type Service } from '#lib/api/swarm.ts';
	import { serviceStack } from '#lib/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { kindLabel } from '#lib/stores/environments.ts';
	import { kubeNs } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { envProblems, isSettling, stackKind, stackStatus } from '#lib/stacks.ts';
	import { dateTime } from '#lib/format.ts';
	import { gitFormFromStack, gitFormProblem, gitSettingsPayload, isGitStack, newWebhookId, shortCommit, webhookUrl, type GitForm } from '#lib/git-stacks.ts';

	const id = $derived(Number(page.params.id));
	let stack = $state<Stack | null>(null);
	let error = $state<ApiError | null>(null);
	let file = $state('');
	let original = $state('');
	let valid = $state(true);
	let vars = $state<StackEnvVar[]>([]);
	let prune = $state(false);
	let pull = $state(false);
	/** Webhook switch of a stack stored as a file (git stacks keep it in their settings). */
	let hookOn = $state<boolean | null>(null);
	let busy = $state<string | null>(null);
	let formError = $state<string | null>(null);
	let containers = $state<ContainerSummary[]>([]);
	let services = $state<Service[]>([]);

	const kind = $derived(stack ? stackKind(stack) : null);
	const env = $derived(stack ? envs.list.find((e) => e.id === stack!.EndpointId) : undefined);
	const dirty = $derived(file !== original || JSON.stringify(vars) !== JSON.stringify(stack?.Env ?? []));

	// Git-backed stacks.
	const git = $derived(isGitStack(stack));
	const hook = $derived(stack?.AutoUpdate?.Webhook || stack?.Webhook || '');
	const hookWanted = $derived(hookOn ?? !!hook);
	let reference = $state('');
	let settings = $state<GitForm | null>(null);
	let settingsError = $state<string | null>(null);

	function resetGit(s: Stack) {
		reference = s.GitConfig?.ReferenceName ?? '';
		settings = gitFormFromStack(s);
		settingsError = null;
	}

	async function loadStack() {
		const r = await stackApi.get(id);
		if (r.ok) {
			const first = !stack;
			// A webhook or auto-update deployed another commit: show its file.
			if (!first && r.data?.GitConfig && r.data.GitConfig.ConfigHash !== stack?.GitConfig?.ConfigHash) void loadFile();
			stack = r.data;
			error = null;
			if (first) vars = (r.data?.Env ?? []).map((v) => ({ ...v }));
			if (first && r.data && isGitStack(r.data)) resetGit(r.data);
			if (r.data && stackKind(r.data) === 'compose') void loadContainers(r.data);
			if (r.data && stackKind(r.data) === 'swarm') void loadServices(r.data);
		} else error = r.error;
	}

	async function loadFile() {
		const r = await stackApi.file(id);
		if (r.ok) file = original = r.data?.StackFileContent ?? '';
	}

	async function loadServices(s: Stack) {
		const r = await swarm(s.EndpointId).services({ quiet: true });
		if (r.ok) services = (r.data ?? []).filter((x) => serviceStack(x.Spec) === s.Name).sort((a, b) => a.Spec.Name.localeCompare(b.Spec.Name));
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
		if (kind !== 'kubernetes' && envProblems(cleanVars).length) return void (formError = envProblems(cleanVars)[0]!);
		busy = 'update';
		const Webhook = kind === 'kubernetes' || hookWanted === !!hook ? undefined : hookWanted ? newWebhookId() : '';
		const r = await stackApi.update(stack.Id, stack.EndpointId, { StackFileContent: file, Env: cleanVars, Prune: prune, PullImage: pull, Webhook });
		busy = null;
		if (!r.ok) return void (formError = r.error.text);
		hookOn = null;
		original = file;
		if (r.data) stack = r.data;
		vars = cleanVars;
		toasts.success(`Stack ${stack.Name} updated.`);
		void loadStack();
	}

	async function pullAndRedeploy() {
		if (!stack?.GitConfig) return;
		formError = null;
		const cleanVars = vars.filter((v) => v.name.trim() || v.value).map((v) => ({ name: v.name.trim(), value: v.value }));
		if (kind !== 'kubernetes' && envProblems(cleanVars).length) return void (formError = envProblems(cleanVars)[0]!);
		busy = 'git-redeploy';
		const ref = reference.trim();
		const r = await stackApi.gitRedeploy(stack.Id, stack.EndpointId, {
			...(ref !== stack.GitConfig.ReferenceName ? { RepositoryReferenceName: ref } : {}),
			...(kind === 'compose' ? { Env: cleanVars, PullImage: pull } : kind === 'swarm' ? { Env: cleanVars, PullImage: pull, Prune: prune } : { Prune: prune })
		});
		busy = null;
		if (!r.ok) return void (formError = r.error.text);
		if (r.data) {
			stack = r.data;
			resetGit(r.data);
		}
		vars = cleanVars;
		toasts.success(`Stack ${stack.Name}: pulled ${shortCommit(stack.GitConfig?.ConfigHash)} and redeploying.`);
		void loadFile();
		void loadStack();
	}

	async function saveGitSettings(e: SubmitEvent) {
		e.preventDefault();
		if (!stack || !settings) return;
		settingsError = gitFormProblem(settings, false);
		if (settingsError) return;
		busy = 'git-settings';
		const r = await stackApi.gitUpdate(stack.Id, stack.EndpointId, gitSettingsPayload(settings));
		busy = null;
		if (!r.ok) return void (settingsError = r.error.text);
		if (r.data) {
			stack = r.data;
			resetGit(r.data);
		}
		toasts.success('Git settings saved.');
	}

	async function copyWebhook() {
		try {
			await navigator.clipboard.writeText(webhookUrl(location.origin, hook));
			toasts.success('Webhook URL copied.');
		} catch {
			toasts.warn('Copy failed: select the URL and copy it manually.');
		}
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
					: kind === 'swarm'
						? `Delete ${stack.Name}? Its services, networks, configs and secrets are removed from the Swarm (named volumes are kept on the nodes).`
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

	function openService(svc: Service) {
		if (!stack) return;
		envs.select(stack.EndpointId);
		void goto(`/docker/services/${svc.ID}`);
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
			{#if kind !== 'kubernetes'}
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
			{#if kind === 'swarm' && stack.SwarmId}<dt>Swarm cluster</dt><dd class="mono">{stack.SwarmId}</dd>{/if}
			{#if stack.GitConfig}
				{@const g = stack.GitConfig}
				<dt>Repository</dt>
				<dd class="mono wrap">{g.URL}</dd>
				<dt>Reference</dt>
				<dd class="mono">{g.ReferenceName || 'default branch'}</dd>
				<dt>File</dt>
				<dd class="mono wrap">{g.ConfigFilePath}</dd>
				<dt>Commit</dt>
				<dd class="mono" title={g.ConfigHash}>{shortCommit(g.ConfigHash) || 'unknown'}</dd>
				<dt>Auto-update</dt>
				<dd>{stack.AutoUpdate?.Interval ? `every ${stack.AutoUpdate.Interval}` : 'polling off'}{hook ? ' · webhook' : ''}</dd>
				{#if hook}
					<dt>Webhook</dt>
					<dd class="hookrow">
						<code class="mono wrap">{webhookUrl(location.origin, hook)}</code>
						<button class="btn small" type="button" onclick={copyWebhook}>Copy</button>
					</dd>
				{/if}
			{/if}
			<dt>Created</dt>
			<dd>{dateTime(stack.CreationDate)}{stack.CreatedBy ? ` by ${stack.CreatedBy}` : ''}</dd>
			{#if stack.UpdateDate}<dt>Updated</dt><dd>{dateTime(stack.UpdateDate)}{stack.UpdatedBy ? ` by ${stack.UpdatedBy}` : ''}</dd>{/if}
			{#if kind === 'swarm'}
				<dt>Services</dt>
				<dd>
					{#each services as svc (svc.ID)}
						<button type="button" class="link" onclick={() => openService(svc)}>{svc.Spec.Name}</button>
						{#if svc.ServiceStatus}<span class="muted">({svc.ServiceStatus.RunningTasks}/{svc.ServiceStatus.DesiredTasks})</span>{/if}
					{:else}<span class="muted">none</span>{/each}
				</dd>
			{/if}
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

	<AccessControl control={stack.ResourceControl} resourceId={stackResourceId(stack.EndpointId, stack.Name)} type={RC_STACK} noun="stack" onsaved={() => loadStack()} />

	{#if git}
		<section class="card">
			<h2>{kind === 'kubernetes' ? 'Manifests' : 'Compose file'} <span class="muted small">from the repository, read-only</span></h2>
			<CodeEditor value={file} readonly label="Stack file (read-only)" height="420px" />
			{#if kind !== 'kubernetes'}
				<h2>Environment variables</h2>
				<EnvVarsEditor bind:vars />
			{/if}
			<div class="options">
				<label class="inline ref">Reference <input class="input mono" bind:value={reference} aria-label="Git reference to deploy" /></label>
				{#if kind === 'kubernetes'}
					<label class="inline"><input type="checkbox" bind:checked={prune} /> Prune (delete objects removed from the manifests)</label>
				{:else}
					{#if kind === 'swarm'}<label class="inline"><input type="checkbox" bind:checked={prune} /> Prune (remove services no longer in the file)</label>{/if}
					<label class="inline"><input type="checkbox" bind:checked={pull} /> Pull images again</label>
				{/if}
			</div>
			{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
			<div class="btn-row">
				<button class="btn primary" type="button" disabled={!!busy || isSettling(stack)} onclick={pullAndRedeploy}>{busy === 'git-redeploy' ? 'Pulling…' : 'Pull and redeploy'}</button>
			</div>
		</section>

		{#if settings}
			<section class="card">
				<h2>Git settings</h2>
				<form class="form" onsubmit={saveGitSettings}>
					<div class="options">
						<label class="inline"><input type="checkbox" bind:checked={settings.auth} /> Authentication</label>
						<label class="inline"><input type="checkbox" bind:checked={settings.skipTls} /> Skip TLS verification</label>
					</div>
					{#if settings.auth}
						<div class="pair">
							<label>Username <input class="input" autocomplete="off" bind:value={settings.username} /></label>
							<label
								>Password or token {#if stack.GitConfig?.Authentication}<span class="hint">Leave empty to keep the stored one.</span>{/if}
								<input class="input" type="password" autocomplete="new-password" bind:value={settings.password} />
							</label>
						</div>
					{/if}
					<div class="options">
						<label class="inline"><input type="checkbox" bind:checked={settings.polling} /> Poll the repository every</label>
						<input class="input mono interval" aria-label="Polling interval" disabled={!settings.polling} bind:value={settings.interval} />
						<label class="inline"
							><input type="checkbox" checked={!!settings.webhook} onchange={(e) => settings && (settings.webhook = e.currentTarget.checked ? newWebhookId() : '')} /> Webhook</label
						>
						{#if kind !== 'kubernetes'}<label class="inline"><input type="checkbox" bind:checked={settings.forcePull} /> Pull images on automatic updates</label>{/if}
					</div>
					{#if settings.webhook && settings.webhook !== hook}<p class="hint">A new webhook URL is created when you save.</p>{/if}
					{#if !settings.webhook && hook}<p class="hint">Saving disables the current webhook URL.</p>{/if}
					{#if settingsError}<p class="form-error" role="alert">{settingsError}</p>{/if}
					<div class="btn-row">
						<button class="btn" type="submit" disabled={!!busy}>{busy === 'git-settings' ? 'Saving…' : 'Save settings'}</button>
						<button class="btn" type="button" onclick={() => stack && resetGit(stack)}>Reset</button>
					</div>
				</form>
			</section>
		{/if}
	{:else}
		<section class="card">
			<h2>{kind === 'kubernetes' ? 'Manifests' : kind === 'swarm' ? 'Stack file' : 'Compose file'}</h2>
			<YamlEditor bind:value={file} bind:valid label="Stack file" height="460px" />
			{#if kind !== 'kubernetes'}
				<h2>Environment variables</h2>
				<EnvVarsEditor bind:vars />
			{/if}
			<div class="options">
				<label class="inline"><input type="checkbox" bind:checked={prune} /> Prune ({kind === 'kubernetes' ? 'delete objects removed from the manifests' : 'remove services no longer in the file'})</label>
				{#if kind !== 'kubernetes'}
					<label class="inline"><input type="checkbox" bind:checked={pull} /> Pull images again</label>
					<label class="inline"
						><input type="checkbox" checked={hookWanted} onchange={(e) => (hookOn = e.currentTarget.checked)} /> Webhook (pull the images and redeploy when called)</label
					>
				{/if}
			</div>
			{#if kind !== 'kubernetes'}
				{#if hook && hookWanted}
					<p class="hookrow">
						<code class="mono wrap">{webhookUrl(location.origin, hook)}</code>
						<button class="btn small" type="button" onclick={copyWebhook}>Copy</button>
					</p>
				{:else if hookWanted}
					<p class="hint">A webhook URL is created when you redeploy.</p>
				{:else if hook}
					<p class="hint">Redeploying disables the current webhook URL.</p>
				{/if}
			{/if}
			{#if formError}<p class="form-error" role="alert">{formError}</p>{/if}
			<div class="btn-row">
				<button class="btn primary" type="button" disabled={!!busy || isSettling(stack)} onclick={redeploy}>{busy === 'update' ? 'Deploying…' : dirty ? 'Update and redeploy' : 'Redeploy'}</button>
				{#if dirty}<button class="btn" type="button" onclick={() => ((file = original), (vars = (stack?.Env ?? []).map((v) => ({ ...v }))))}>Discard changes</button>{/if}
			</div>
		</section>
	{/if}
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
	.small {
		font-size: 12px;
		font-weight: normal;
	}
	.wrap {
		overflow-wrap: anywhere;
	}
	.hookrow {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.ref input {
		width: 200px;
	}
	.interval {
		width: 90px;
	}
	.pair {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
		gap: 12px;
	}
	.link {
		padding: 0;
		border: 0;
		background: none;
		color: var(--accent);
		cursor: pointer;
	}
</style>
