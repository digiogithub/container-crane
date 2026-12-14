<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import StreamLogs from '#lib/components/StreamLogs.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { swarm, webhooks, type Service, type ServiceWebhook, type Task } from '#lib/api/swarm.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { poll } from '#lib/stores/kube-namespace.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import {
		formatDuration,
		runningTasksByService,
		scaledSpec,
		serviceImage,
		serviceMode,
		servicePorts,
		serviceReplicas,
		serviceStack,
		serviceWebhookUrl,
		sortTasks,
		taskName,
		taskStateTone
	} from '#lib/swarm.ts';
	import { age, bytes, dateTime, shortId } from '#lib/format.ts';

	const TABS = [
		{ id: 'overview', label: 'Overview' },
		{ id: 'tasks', label: 'Tasks' },
		{ id: 'logs', label: 'Logs' },
		{ id: 'inspect', label: 'Inspect' }
	] as const;
	type Tab = (typeof TABS)[number]['id'];

	const env = envs.selectedId!;
	const api = swarm(env);
	const id = $derived(page.params.id ?? '');
	const tab = $derived<Tab>((TABS.find((t) => t.id === page.url.searchParams.get('tab'))?.id ?? 'overview') as Tab);

	let service = $state<Service | null>(null);
	let tasks = $state<Task[]>([]);
	let nodeNames = $state<Map<string, string>>(new Map());
	let hooks = $state<ServiceWebhook[]>([]);
	let error = $state<ApiError | null>(null);
	let busy = $state<string | null>(null);
	let replicasInput = $state('');
	let showHistory = $state(false);
	let hookTag = $state('');

	const spec = $derived(service?.Spec);
	const name = $derived(spec?.Name ?? id.slice(0, 12));
	const mode = $derived(spec ? serviceMode(spec) : null);
	const replicas = $derived(service ? serviceReplicas(service, runningTasksByService(tasks).get(service.ID)) : null);
	const shownTasks = $derived(showHistory ? tasks : tasks.filter((t) => t.DesiredState === 'running' || t.Status.State === 'running'));
	const stack = $derived(spec ? serviceStack(spec) : '');
	const tty = $derived(!!spec?.TaskTemplate.ContainerSpec.TTY);

	async function load() {
		const r = await api.service(id);
		if (r.ok && r.data) {
			const first = !service;
			service = r.data;
			error = null;
			if (first || busy !== 'scale') replicasInput = String(r.data.Spec.Mode.Replicated?.Replicas ?? '');
		} else if (!r.ok) error = r.error;
		const [t, n] = await Promise.all([api.tasks({ service: [id] }, { quiet: true }), api.nodes({ quiet: true })]);
		if (t.ok) tasks = sortTasks(t.data ?? []);
		if (n.ok) nodeNames = new Map((n.data ?? []).map((x) => [x.ID, x.Description?.Hostname || x.ID.slice(0, 12)]));
	}

	async function loadHooks() {
		const r = await webhooks.list(id, env, { quiet: true });
		if (r.ok) hooks = r.data ?? [];
	}

	onMount(() => {
		void loadHooks();
		return poll(() => void load(), 5000);
	});

	function selectTab(t: Tab) {
		const url = new URL(page.url.href);
		if (t === 'overview') url.searchParams.delete('tab');
		else url.searchParams.set('tab', t);
		void goto(url, { replace: true, reset: false });
	}

	async function scale(e: SubmitEvent) {
		e.preventDefault();
		if (!service) return;
		const n = Number(replicasInput.trim());
		if (!/^\d+$/.test(replicasInput.trim()) || n > 10_000) return void toasts.error('Replicas must be a whole number.');
		busy = 'scale';
		const r = await api.updateService(service.ID, service.Version.Index, scaledSpec(service.Spec, n));
		busy = null;
		if (r.ok) toasts.success(`${name} scaled to ${n}.`);
		void load();
	}

	async function forceUpdate() {
		if (!service) return;
		const answer = await confirmer.ask({
			title: 'Force update',
			message: `Redeploy every task of ${name}, following its update settings?`,
			confirmLabel: 'Update',
			option: 'Pull the image again'
		});
		if (!answer.confirmed) return;
		busy = 'force';
		const r = await api.forceUpdate(service.ID, answer.option);
		busy = null;
		if (r.ok) toasts.success(`${name}: tasks are being redeployed.`);
		void load();
	}

	async function rollback() {
		if (!service) return;
		const ok = await confirmer.confirm({
			title: 'Roll back service',
			message: `Return ${name} to its previous configuration${service.PreviousSpec ? ` (image ${serviceImage(service.PreviousSpec)})` : ''}?`,
			confirmLabel: 'Roll back',
			danger: true
		});
		if (!ok) return;
		busy = 'rollback';
		const r = await api.updateService(service.ID, service.Version.Index, service.Spec, { rollback: true });
		busy = null;
		if (r.ok) toasts.success(`${name}: rolling back.`);
		void load();
	}

	async function remove() {
		if (!service) return;
		const ok = await confirmer.confirm({
			title: 'Delete service',
			message: `Delete ${name}? All its tasks are stopped and removed.${stack ? ` It belongs to stack ${stack}: redeploying the stack creates it again.` : ''}`,
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		busy = 'delete';
		const r = await api.removeService(service.ID);
		busy = null;
		if (r.ok) {
			toasts.success(`Service ${name} deleted.`);
			void goto('/docker/services');
		}
	}

	async function createHook() {
		busy = 'hook';
		const r = await webhooks.create(id, env);
		busy = null;
		if (r.ok) toasts.success('Webhook created.');
		void loadHooks();
	}

	async function removeHook(h: ServiceWebhook) {
		const ok = await confirmer.confirm({
			title: 'Delete webhook',
			message: 'Delete this webhook? Callers of its URL get an error from now on.',
			confirmLabel: 'Delete',
			danger: true
		});
		if (!ok) return;
		const r = await webhooks.remove(h.Id);
		if (r.ok) toasts.success('Webhook deleted.');
		void loadHooks();
	}

	async function copy(text: string) {
		try {
			await navigator.clipboard.writeText(text);
			toasts.success('Webhook URL copied.');
		} catch {
			toasts.warn('Copy failed: select the URL and copy it manually.');
		}
	}
</script>

<svelte:head><title>{name} · Services · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/docker/services">Services</a> / {name}
		{#if replicas}<Badge tone={replicas.tone}>{replicas.text}</Badge>{/if}
		{#if service?.UpdateStatus?.State}<Badge tone={service.UpdateStatus.State.includes('paused') ? 'danger' : service.UpdateStatus.State === 'completed' ? 'ok' : 'warn'}>update {service.UpdateStatus.State.replaceAll('_', ' ')}</Badge>{/if}
	</h1>
	{#if service}
		<div class="btn-row">
			<a class="btn" href="/docker/services/new?edit={encodeURIComponent(service.ID)}">Edit</a>
			<button class="btn" type="button" disabled={!!busy} onclick={forceUpdate}>{busy === 'force' ? 'Updating…' : 'Force update'}</button>
			<button class="btn" type="button" disabled={!!busy || !service.PreviousSpec} title={service.PreviousSpec ? '' : 'No previous configuration'} onclick={rollback}>{busy === 'rollback' ? 'Rolling back…' : 'Roll back'}</button>
			<button class="btn" type="button" disabled={!!busy} onclick={remove}>{busy === 'delete' ? 'Deleting…' : 'Delete'}</button>
		</div>
	{/if}
</div>

{#if error}<ErrorState {error} onretry={load} />{/if}
{#if service?.UpdateStatus?.Message}<p class="card update-msg">{service.UpdateStatus.Message}</p>{/if}

<div class="tabs" role="tablist" aria-label="Service">
	{#each TABS as t (t.id)}
		<button type="button" role="tab" aria-selected={tab === t.id} onclick={() => selectTab(t.id)}>{t.label}</button>
	{/each}
</div>

<div class="panel" role="tabpanel">
	{#if !service || !spec}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else if tab === 'overview'}
		{@const tt = spec.TaskTemplate}
		{@const cs = tt.ContainerSpec}
		<div class="overview">
			<section class="card">
				<h2>Service</h2>
				<dl class="props">
					<dt>ID</dt>
					<dd class="mono">{service.ID}</dd>
					<dt>Image</dt>
					<dd class="mono wrap" title={cs.Image}>{serviceImage(spec)}</dd>
					<dt>Mode</dt>
					<dd>{mode}</dd>
					{#if stack}<dt>Stack</dt><dd>{stack}</dd>{/if}
					<dt>Ports</dt>
					<dd class="mono">{servicePorts(service) || '—'}</dd>
					{#if cs.Command?.length}<dt>Entrypoint</dt><dd class="mono wrap">{cs.Command.join(' ')}</dd>{/if}
					{#if cs.Args?.length}<dt>Command</dt><dd class="mono wrap">{cs.Args.join(' ')}</dd>{/if}
					<dt>Created</dt>
					<dd>{dateTime(service.CreatedAt)}</dd>
					<dt>Updated</dt>
					<dd>{dateTime(service.UpdatedAt)}</dd>
				</dl>
				{#if mode === 'replicated'}
					<form class="scale" onsubmit={scale}>
						<label class="inline">Replicas <input class="input mono" inputmode="numeric" bind:value={replicasInput} aria-label="Replicas" /></label>
						<button class="btn" type="submit" disabled={!!busy || replicasInput.trim() === String(spec.Mode.Replicated?.Replicas ?? '')}>{busy === 'scale' ? 'Scaling…' : 'Scale'}</button>
					</form>
				{/if}
			</section>
			<section class="card">
				<h2>Scheduling</h2>
				<dl class="props">
					<dt>Constraints</dt>
					<dd class="mono wrap">{tt.Placement?.Constraints?.join(', ') || 'none'}</dd>
					<dt>Restart</dt>
					<dd>
						{tt.RestartPolicy?.Condition ?? 'any'}{tt.RestartPolicy?.Delay ? ` · delay ${formatDuration(tt.RestartPolicy.Delay)}` : ''}{tt.RestartPolicy?.MaxAttempts
							? ` · max ${tt.RestartPolicy.MaxAttempts} attempts`
							: ''}
					</dd>
					<dt>Updates</dt>
					<dd>
						{spec.UpdateConfig?.Parallelism ?? 1} at a time{spec.UpdateConfig?.Delay ? ` · delay ${formatDuration(spec.UpdateConfig.Delay)}` : ''} · {spec.UpdateConfig?.Order ?? 'stop-first'} · on failure {spec
							.UpdateConfig?.FailureAction ?? 'pause'}
					</dd>
					<dt>Limits</dt>
					<dd>
						{tt.Resources?.Limits?.NanoCPUs ? `${tt.Resources.Limits.NanoCPUs / 1e9} CPU` : 'no CPU limit'} · {tt.Resources?.Limits?.MemoryBytes ? bytes(tt.Resources.Limits.MemoryBytes) : 'no memory limit'}
					</dd>
					<dt>Reservations</dt>
					<dd>
						{tt.Resources?.Reservations?.NanoCPUs ? `${tt.Resources.Reservations.NanoCPUs / 1e9} CPU` : '—'} · {tt.Resources?.Reservations?.MemoryBytes ? bytes(tt.Resources.Reservations.MemoryBytes) : '—'}
					</dd>
					<dt>Networks</dt>
					<dd class="mono">{[...(tt.Networks ?? []), ...(spec.Networks ?? [])].map((n) => n.Target).join(', ') || '—'}</dd>
				</dl>
			</section>
			{#if cs.Mounts?.length}
				<section class="card">
					<h2>Mounts</h2>
					<dl class="props">
						{#each cs.Mounts as m (m.Target)}
							<dt class="mono">{m.Target}</dt>
							<dd>{m.Type}: {m.Source || '(anonymous)'}{m.ReadOnly ? ' (read-only)' : ''}</dd>
						{/each}
					</dl>
				</section>
			{/if}
			{#if cs.Env?.length}
				<section class="card">
					<h2>Environment</h2>
					<ul class="env mono">
						{#each cs.Env as e, i (i)}<li>{e}</li>{/each}
					</ul>
				</section>
			{/if}
			{#if spec.Labels && Object.keys(spec.Labels).length}
				<section class="card">
					<h2>Labels</h2>
					<dl class="props">
						{#each Object.entries(spec.Labels) as [k, v] (k)}<dt class="mono">{k}</dt><dd class="mono wrap">{v}</dd>{/each}
					</dl>
				</section>
			{/if}
			<section class="card">
				<h2>Webhooks</h2>
				<p class="hint">A POST to a webhook URL pulls the image again and redeploys the service. Add <code class="mono">?tag=…</code> to switch to another tag of the image.</p>
				{#each hooks as h (h.Id)}
					{@const url = serviceWebhookUrl(location.origin, h.Token, hookTag)}
					<div class="hookrow">
						<code class="mono wrap">{url}</code>
						<button class="btn small" type="button" onclick={() => copy(url)}>Copy</button>
						<button class="btn small" type="button" onclick={() => removeHook(h)}>Delete</button>
					</div>
				{:else}
					<p class="muted">No webhook.</p>
				{/each}
				<div class="btn-row">
					<button class="btn small" type="button" disabled={!!busy} onclick={createHook}>{busy === 'hook' ? 'Creating…' : 'Create webhook'}</button>
					{#if hooks.length}<label class="inline">Tag in copied URL <input class="input mono tag" placeholder="optional" bind:value={hookTag} /></label>{/if}
				</div>
			</section>
		</div>
	{:else if tab === 'tasks'}
		<section class="card">
			<div class="tasks-head">
				<h2>Tasks ({shownTasks.length})</h2>
				<label class="inline"><input type="checkbox" bind:checked={showHistory} /> Show stopped tasks</label>
			</div>
			<table class="simple">
				<thead><tr><th>Task</th><th>State</th><th>Desired</th><th>Node</th><th>Image</th><th>Since</th><th>Message</th></tr></thead>
				<tbody>
					{#each shownTasks as t (t.ID)}
						<tr>
							<td class="mono" title={t.ID}>{taskName(t, name)}</td>
							<td><Badge tone={taskStateTone(t.Status.State)}>{t.Status.State}</Badge></td>
							<td>{t.DesiredState}</td>
							<td>{#if t.NodeID}<a href="/docker/swarm/nodes/{t.NodeID}">{nodeNames.get(t.NodeID) ?? shortId(t.NodeID)}</a>{/if}</td>
							<td class="mono">{(t.Spec?.ContainerSpec?.Image ?? '').replace(/@sha256:[0-9a-f]+$/, '')}</td>
							<td title={dateTime(t.Status.Timestamp)}>{age(t.Status.Timestamp)}</td>
							<td class="msg" class:form-error={!!t.Status.Err}>{t.Status.Err || t.Status.Message || ''}</td>
						</tr>
					{:else}
						<tr><td colspan="7" class="muted">No tasks.</td></tr>
					{/each}
				</tbody>
			</table>
		</section>
	{:else if tab === 'logs'}
		<StreamLogs framing={tty ? 'raw' : 'docker'} open={(signal) => api.logs(id, { signal, tail: 1000, timestamps: true })} />
	{:else}
		<pre class="json">{JSON.stringify(service, null, 2)}</pre>
	{/if}
</div>

<style>
	h1 {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		overflow-wrap: anywhere;
	}
	.crumb {
		color: var(--fg-muted);
		text-decoration: none;
		font-weight: normal;
	}
	a.btn {
		text-decoration: none;
		color: var(--fg);
	}
	.update-msg {
		margin: 0 0 12px;
	}
	.panel {
		flex: 1;
		min-height: 0;
		display: flex;
		flex-direction: column;
	}
	.overview {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(420px, 1fr));
		gap: 16px;
		align-content: start;
	}
	h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	.wrap {
		overflow-wrap: anywhere;
	}
	.env {
		margin: 0;
		padding-left: 18px;
		overflow-wrap: anywhere;
	}
	.scale {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 12px;
	}
	.scale input {
		width: 90px;
	}
	.inline {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	.hookrow {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
		margin-bottom: 8px;
	}
	.hint {
		margin: 0 0 10px;
	}
	.tag {
		width: 120px;
	}
	.tasks-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
	}
	.msg {
		max-width: 320px;
		overflow-wrap: anywhere;
	}
	pre.json {
		flex: 1;
	}
</style>
