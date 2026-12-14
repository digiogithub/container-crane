<script lang="ts">
	import { onMount } from 'svelte';
	import { api, type ApiResult } from '#lib/api/client.ts';
	import type { Status, SystemInfo } from '#lib/api/types.ts';
	import Badge from '#lib/components/Badge.svelte';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily, envStatus, kindLabel } from '#lib/stores/environments.ts';

	let status = $state<ApiResult<Status> | null>(null);
	let info = $state<ApiResult<SystemInfo> | null>(null);
	let loading = $state(false);

	async function refresh() {
		loading = true;
		[status, info] = await Promise.all([api.status(), api.systemInfo()]);
		loading = false;
	}

	onMount(() => {
		void refresh();
		const t = setInterval(() => void refresh(), 30_000);
		return () => clearInterval(t);
	});

	function uptime(secs: number): string {
		const d = Math.floor(secs / 86400);
		const h = Math.floor((secs % 86400) / 3600);
		const m = Math.floor((secs % 3600) / 60);
		return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m ${secs % 60}s`;
	}
</script>

<svelte:head><title>Dashboard · container-crane</title></svelte:head>

<div class="page-header">
	<h1>Dashboard</h1>
	<button class="btn" type="button" onclick={refresh} disabled={loading}>{loading ? 'Refreshing…' : 'Refresh'}</button>
</div>

{#if status && !status.ok}
	<div class="card offline" role="alert">
		<strong>Server unreachable.</strong>
		<span class="muted">{status.error.message}. The UI keeps working offline; data reloads automatically.</span>
	</div>
{/if}

<section class="grid" aria-label="Server">
	<article class="card">
		<h2>Status</h2>
		{#if !status}
			<p class="muted">Loading…</p>
		{:else if status.ok}
			<dl>
				<dt>Version</dt>
				<dd>{status.data.Version}</dd>
				<dt>Instance</dt>
				<dd><code>{status.data.InstanceID}</code></dd>
			</dl>
		{:else}
			<p class="muted">Unavailable ({status.error.kind})</p>
		{/if}
	</article>
	<article class="card">
		<h2>System</h2>
		{#if !info}
			<p class="muted">Loading…</p>
		{:else if info.ok}
			<dl>
				<dt>Name</dt>
				<dd>{info.data.name}</dd>
				<dt>Version</dt>
				<dd>{info.data.version}</dd>
				<dt>Compat version</dt>
				<dd>{info.data.compat_version}</dd>
				<dt>Uptime</dt>
				<dd>{uptime(info.data.uptime_secs)}</dd>
			</dl>
		{:else}
			<p class="muted">Unavailable ({info.error.kind})</p>
		{/if}
	</article>
	<article class="card">
		<h2>Environments</h2>
		{#if envs.list.length === 0}
			<p class="muted">{envs.loaded ? 'None yet.' : 'Loading…'} <a href="/environments">Manage environments</a></p>
		{:else}
			<ul class="envs">
				{#each envs.list as env (env.id)}
					{@const status = envStatus(envs.endpoints[env.id])}
					<li>
						<a
							href={envFamily(env.kind) === 'kubernetes' ? '/kubernetes/pods' : '/docker/containers'}
							onclick={() => envs.select(env.id)}>{env.name}</a
						>
						<span class="muted">{kindLabel(env.kind)}</span>
						<Badge tone={status === 'up' ? 'ok' : status === 'down' ? 'danger' : 'muted'}>{status}</Badge>
					</li>
				{/each}
			</ul>
		{/if}
	</article>
	<article class="card">
		<h2>Get started</h2>
		<p class="muted">Press <kbd>Ctrl</kbd>/<kbd>⌘</kbd> + <kbd>K</kbd> to jump anywhere, or <kbd>?</kbd> for all shortcuts.</p>
	</article>
</section>

<style>
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
		gap: 16px;
	}
	h2 {
		margin: 0 0 10px;
		font-size: 15px;
	}
	dl {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 4px 12px;
		margin: 0;
	}
	dt {
		color: var(--fg-muted);
	}
	dd {
		margin: 0;
		overflow-wrap: anywhere;
	}
	.envs {
		display: grid;
		gap: 6px;
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.envs li {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.envs .muted {
		flex: 1;
		font-size: 12.5px;
	}
	.offline {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
		margin-bottom: 16px;
		border-color: var(--warn);
	}
</style>
