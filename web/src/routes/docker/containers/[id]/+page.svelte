<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import ErrorState from '#lib/components/ErrorState.svelte';
	import StreamLogs from '#lib/components/StreamLogs.svelte';
	import ExecConsole from '#lib/terminal/ExecConsole.svelte';
	import type { ApiError } from '#lib/api/client.ts';
	import { docker, type ContainerAction, type ContainerInspect } from '#lib/api/docker.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { confirmer } from '#lib/stores/confirm.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { watchDockerEvents } from '#lib/stores/docker-events.ts';
	import { dateTime } from '#lib/format.ts';
	import { stateTone } from '../state.ts';

	const TABS = [
		{ id: 'overview', label: 'Overview' },
		{ id: 'logs', label: 'Logs' },
		{ id: 'console', label: 'Console' },
		{ id: 'inspect', label: 'Inspect' }
	] as const;
	type Tab = (typeof TABS)[number]['id'];

	const env = envs.selectedId!;
	const api = docker(env);
	const id = $derived(page.params.id ?? '');
	const tab = $derived<Tab>((TABS.find((t) => t.id === page.url.searchParams.get('tab'))?.id ?? 'overview') as Tab);

	let info = $state<ContainerInspect | null>(null);
	let error = $state<ApiError | null>(null);
	let busy = $state(false);

	const name = $derived(info?.Name.replace(/^\//, '') ?? id.slice(0, 12));
	const running = $derived(info?.State.Running ?? false);

	async function load() {
		const r = await api.inspect(id);
		if (r.ok) {
			info = r.data;
			error = null;
		} else error = r.error;
	}

	onMount(() => {
		void load();
		return watchDockerEvents(env, ['container'], () => void load());
	});

	function selectTab(t: Tab) {
		const url = new URL(page.url.href);
		if (t === 'overview') url.searchParams.delete('tab');
		else url.searchParams.set('tab', t);
		void goto(url, { replace: true, reset: false });
	}

	async function act(action: ContainerAction) {
		busy = true;
		const r = await api.action(id, action);
		busy = false;
		if (r.ok) toasts.success(`${name}: ${action} done.`);
		void load();
	}

	async function remove() {
		const answer = await confirmer.ask({
			title: 'Remove container',
			message: `Remove ${name}?${running ? ' It is running and will be stopped (forced removal).' : ''} This cannot be undone.`,
			confirmLabel: 'Remove',
			danger: true,
			option: 'Also remove its anonymous volumes'
		});
		if (!answer.confirmed) return;
		const r = await api.remove(id, running, answer.option);
		if (r.ok) {
			toasts.success(`${name} removed.`);
			void goto('/docker/containers');
		}
	}

	function ports(i: ContainerInspect): string[] {
		return Object.entries(i.NetworkSettings.Ports ?? {}).map(([port, binds]) =>
			binds?.length ? `${binds.map((b) => `${b.HostIp || '0.0.0.0'}:${b.HostPort}`).join(', ')} → ${port}` : port
		);
	}
</script>

<svelte:head><title>{name} · Containers · container-crane</title></svelte:head>

<div class="page-header">
	<h1>
		<a class="crumb" href="/docker/containers">Containers</a> / {name}
		{#if info}<Badge tone={stateTone(info.State.Status, info.State.Health ? `(${info.State.Health.Status})` : '')}>{info.State.Status}</Badge>{/if}
	</h1>
	<div class="btn-row">
		{#if running}
			<button class="btn" type="button" disabled={busy} onclick={() => act('stop')}>Stop</button>
			<button class="btn" type="button" disabled={busy} onclick={() => act('restart')}>Restart</button>
			<button class="btn" type="button" disabled={busy} onclick={() => act('kill')}>Kill</button>
		{:else}
			<button class="btn" type="button" disabled={busy || !info} onclick={() => act('start')}>Start</button>
		{/if}
		<a class="btn" href="/docker/containers/new?from={encodeURIComponent(id)}" class:disabled={!info} title="Create a new container with the same settings">Duplicate</a>
		<a class="btn" href="/docker/containers/new?from={encodeURIComponent(id)}&mode=edit" class:disabled={!info} title="Recreate this container with changed settings">Edit</a>
		<button class="btn" type="button" disabled={busy || !info} onclick={remove}>Remove</button>
	</div>
</div>

{#if error}
	<ErrorState {error} onretry={load} />
{/if}

<div class="tabs" role="tablist" aria-label="Container">
	{#each TABS as t (t.id)}
		<button type="button" role="tab" aria-selected={tab === t.id} onclick={() => selectTab(t.id)}>{t.label}</button>
	{/each}
</div>

<div class="panel" role="tabpanel">
	{#if !info}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else if tab === 'overview'}
		<div class="overview">
			<section class="card">
				<h2>Container</h2>
				<dl class="props">
					<dt>ID</dt>
					<dd class="mono">{info.Id}</dd>
					<dt>Image</dt>
					<dd>{info.Config.Image}</dd>
					<dt>Command</dt>
					<dd class="mono">{[info.Path, ...(info.Args ?? [])].join(' ')}</dd>
					<dt>Created</dt>
					<dd>{dateTime(info.Created)}</dd>
					<dt>Started</dt>
					<dd>{dateTime(info.State.StartedAt)}</dd>
					{#if !running}<dt>Finished</dt><dd>{dateTime(info.State.FinishedAt)} (exit code {info.State.ExitCode})</dd>{/if}
					<dt>Restart policy</dt>
					<dd>{info.HostConfig.RestartPolicy?.Name || 'no'} · restarted {info.RestartCount}×</dd>
					{#if info.State.Health}<dt>Health</dt><dd>{info.State.Health.Status}</dd>{/if}
					<dt>TTY</dt>
					<dd>{info.Config.Tty ? 'yes' : 'no'}</dd>
				</dl>
			</section>
			<section class="card">
				<h2>Network</h2>
				<dl class="props">
					{#each Object.entries(info.NetworkSettings.Networks ?? {}) as [net, cfg] (net)}
						<dt>{net}</dt>
						<dd>{cfg.IPAddress || '—'}</dd>
					{/each}
					<dt>Ports</dt>
					<dd>{ports(info).join(' · ') || '—'}</dd>
				</dl>
			</section>
			{#if info.Mounts?.length}
				<section class="card">
					<h2>Mounts</h2>
					<dl class="props">
						{#each info.Mounts as m (m.Destination)}
							<dt class="mono">{m.Destination}</dt>
							<dd>{m.Type}: {m.Name ?? m.Source}{m.RW ? '' : ' (read-only)'}</dd>
						{/each}
					</dl>
				</section>
			{/if}
			{#if info.Config.Env?.length}
				<section class="card">
					<h2>Environment</h2>
					<ul class="env mono">
						{#each info.Config.Env as e, i (i)}<li>{e}</li>{/each}
					</ul>
				</section>
			{/if}
			{#if info.Config.Labels && Object.keys(info.Config.Labels).length}
				<section class="card">
					<h2>Labels</h2>
					<dl class="props">
						{#each Object.entries(info.Config.Labels) as [k, v] (k)}<dt class="mono">{k}</dt><dd class="mono">{v}</dd>{/each}
					</dl>
				</section>
			{/if}
		</div>
	{:else if tab === 'logs'}
		<StreamLogs framing={info.Config.Tty ? 'raw' : 'docker'} open={(signal) => api.logs(id, { signal, tail: 1000, timestamps: true })} />
	{:else if tab === 'console'}
		{#if running}
			<ExecConsole {env} containerId={id} />
		{:else}
			<div class="card"><p>The container is not running. Start it to open a console.</p></div>
		{/if}
	{:else}
		<pre class="json">{JSON.stringify(info, null, 2)}</pre>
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
	a.btn.disabled {
		opacity: 0.55;
		pointer-events: none;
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
	.env {
		margin: 0;
		padding-left: 18px;
		overflow-wrap: anywhere;
	}
	pre.json {
		flex: 1;
	}
</style>
