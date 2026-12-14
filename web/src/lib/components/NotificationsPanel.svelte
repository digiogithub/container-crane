<script lang="ts">
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { age, isUnread } from '#lib/stores/notifications.ts';
	import { serverNotifications as server } from '#lib/stores/server-notifications.svelte.ts';
	import { badge, kindLabel, levelLabel, safeLink } from '#lib/notification-center.ts';
	import { untrack } from 'svelte';

	let { open = $bindable() }: { open: boolean } = $props();

	const uid = $props.id();
	let dialog: HTMLDialogElement;
	let returnTo: HTMLElement | null = null;
	let now = $state(Date.now());
	/** `events`: server notifications; `tab`: this tab's messages (toast history). */
	let view = $state<'events' | 'tab'>('events');

	$effect(() => {
		if (open && !dialog.open) {
			returnTo = document.activeElement instanceof HTMLElement ? document.activeElement : null;
			now = Date.now();
			dialog.showModal();
			untrack(() => void server.load());
		} else if (!open && dialog.open) dialog.close();
	});

	// Keep the relative times fresh while the panel is open.
	$effect(() => {
		if (!open) return;
		const timer = setInterval(() => (now = Date.now()), 30_000);
		return () => clearInterval(timer);
	});

	const LABEL = { info: 'Info', success: 'Success', warn: 'Warning', error: 'Error' } as const;
</script>

<dialog
	bind:this={dialog}
	class="panel"
	aria-labelledby="{uid}-title"
	onclose={() => {
		open = false;
		returnTo?.focus();
		returnTo = null;
	}}
	onclick={(e) => {
		// A click on the backdrop (the dialog element itself) closes the panel.
		if (e.target === dialog) open = false;
	}}
>
	{#if open}
		<div class="inner">
			<header>
				<h2 id="{uid}-title">Notifications</h2>
				<div class="btn-row">
					{#if view === 'events'}
						<button class="btn small" type="button" onclick={() => server.markAllRead()} disabled={server.unread === 0}>Mark all read</button>
					{:else}
						<button class="btn small" type="button" onclick={() => toasts.markAllRead()} disabled={toasts.unread === 0}>Mark all read</button>
						<button class="btn small" type="button" onclick={() => toasts.clearHistory()} disabled={toasts.recent.length === 0}>Clear</button>
					{/if}
					<button class="btn small" type="button" aria-label="Close notifications" onclick={() => (open = false)}>×</button>
				</div>
			</header>
			<div class="views" role="tablist" aria-label="Notification lists">
				<button type="button" role="tab" aria-selected={view === 'events'} onclick={() => (view = 'events')}
					>Events{#if badge(server.unread)}<span class="tab-count">{badge(server.unread)}</span>{/if}</button
				>
				<button type="button" role="tab" aria-selected={view === 'tab'} onclick={() => (view = 'tab')}
					>This tab{#if badge(toasts.unread)}<span class="tab-count">{badge(toasts.unread)}</span>{/if}</button
				>
			</div>
			{#if view === 'events'}
				{#if server.error && server.items.length === 0}
					<p class="muted empty" role="alert">Could not load notifications: {server.error.text}</p>
				{:else if server.items.length === 0}
					<p class="muted empty">{server.loading ? 'Loading…' : 'No events yet.'}</p>
				{:else}
					<ul aria-label="Events, newest first">
						{#each server.items as n (n.id)}
							{@const link = safeLink(n.link)}
							<li class={n.level === 'warning' ? 'warn' : n.level} class:unread={!n.read}>
								<span class="sr-only">{levelLabel(n.level)}{n.read ? '' : ', unread'}:</span>
								<span class="text">
									{#if link}<a href={link} onclick={() => (open = false)}>{n.title}</a>{:else}{n.title}{/if}
								</span>
								<time datetime={new Date(n.time * 1000).toISOString()} title={new Date(n.time * 1000).toLocaleString()}>{age(n.time * 1000, now)}</time>
								{#if n.message}<span class="message">{n.message}</span>{/if}
								<span class="meta">{kindLabel(n.kind)}{#if n.environmentName} · {n.environmentName}{/if}</span>
							</li>
						{/each}
					</ul>
					{#if server.more}
						<div class="older"><button class="btn small" type="button" disabled={server.loading} onclick={() => server.loadOlder()}>Older</button></div>
					{/if}
				{/if}
			{:else if toasts.recent.length === 0}
				<p class="muted empty">No notifications in this tab yet.</p>
			{:else}
				<ul aria-label="Notifications, newest first">
					{#each toasts.recent as n (n.id)}
						{@const unread = isUnread(toasts.history, n)}
						<li class="{n.kind}" class:unread>
							<span class="sr-only">{LABEL[n.kind]}{unread ? ', unread' : ''}:</span>
							<span class="text">{n.text}</span>
							<time datetime={new Date(n.time).toISOString()} title={new Date(n.time).toLocaleString()}>{age(n.time, now)}</time>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	{/if}
</dialog>

<style>
	.panel {
		position: fixed;
		inset: calc(var(--topbar-height) + 4px) 12px auto auto;
		margin: 0;
		width: min(420px, calc(100vw - 24px));
		max-height: min(70vh, 560px);
		padding: 0;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-elevated);
		color: var(--fg);
		box-shadow: var(--shadow);
	}
	.panel::backdrop {
		background: transparent;
	}
	.inner {
		display: flex;
		flex-direction: column;
		max-height: inherit;
	}
	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding: 10px 12px;
		border-bottom: 1px solid var(--border);
	}
	h2 {
		margin: 0;
		font-size: 15px;
	}
	.empty {
		margin: 0;
		padding: 16px 12px;
	}
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		overflow-y: auto;
	}
	li {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: 4px 10px;
		padding: 8px 12px;
		border-left: 4px solid var(--info);
		border-bottom: 1px solid var(--border);
		overflow-wrap: anywhere;
	}
	li.success {
		border-left-color: var(--ok);
	}
	li.warn {
		border-left-color: var(--warn);
	}
	li.error {
		border-left-color: var(--danger);
	}
	li.unread {
		background: var(--accent-soft);
	}
	li.unread .text {
		font-weight: 600;
	}
	.views {
		display: flex;
		gap: 4px;
		padding: 6px 12px 0;
		border-bottom: 1px solid var(--border);
	}
	.views button {
		border: 0;
		border-bottom: 2px solid transparent;
		background: none;
		color: var(--fg-muted);
		padding: 6px 8px;
		cursor: pointer;
		font: inherit;
	}
	.views button[aria-selected='true'] {
		color: var(--fg);
		border-bottom-color: var(--accent);
	}
	.tab-count {
		margin-left: 6px;
		padding: 0 6px;
		border-radius: 999px;
		background: var(--accent-soft);
		font-size: 11px;
	}
	.message {
		grid-column: 1 / -1;
		color: var(--fg-muted);
		font-size: 12px;
		white-space: pre-wrap;
		max-height: 6em;
		overflow: hidden;
	}
	.meta {
		grid-column: 1 / -1;
		color: var(--fg-muted);
		font-size: 11px;
	}
	.older {
		padding: 8px 12px;
	}
	time {
		color: var(--fg-muted);
		font-size: 12px;
		white-space: nowrap;
	}
</style>
