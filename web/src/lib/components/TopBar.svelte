<script lang="ts">
	import { formatKeys } from '#lib/commands/shortcuts.ts';
	import { session } from '#lib/stores/session.svelte.ts';
	import { toasts } from '#lib/stores/toast.svelte.ts';
	import { serverNotifications } from '#lib/stores/server-notifications.svelte.ts';
	import { badge } from '#lib/notification-center.ts';
	import EnvSwitcher from './EnvSwitcher.svelte';
	import ThemeSelect from './ThemeSelect.svelte';
	import Icon from './Icon.svelte';
	import { ICONS } from './icons.ts';

	interface Props {
		online: boolean;
		onpalette: () => void;
		onhelp: () => void;
		onnotifications: () => void;
		onmenu: () => void;
		onlogout: () => void;
	}
	let { online, onpalette, onhelp, onnotifications, onmenu, onlogout }: Props = $props();

	// Server events plus this tab's unread messages.
	const unread = $derived(serverNotifications.unread + toasts.unread);
</script>

<header class="topbar">
	<button class="btn menu" type="button" aria-label="Toggle navigation" onclick={onmenu}>☰</button>
	<button class="search" type="button" onclick={onpalette} aria-keyshortcuts="Control+K Meta+K">
		<span>Search or run a command…</span>
		<kbd>{formatKeys('mod+k')}</kbd>
	</button>
	<EnvSwitcher />
	<div class="right">
		{#if !online}
			<span class="offline" role="status">Offline</span>
		{/if}
		<button
			class="btn bell"
			type="button"
			onclick={onnotifications}
			aria-haspopup="dialog"
			aria-label={unread ? `Notifications, ${unread} unread` : 'Notifications'}
			title="Notifications"
		>
			<Icon path={ICONS.bell} size={16} />
			{#if unread}<span class="count" aria-hidden="true">{badge(unread)}</span>{/if}
		</button>
		<button class="btn" type="button" onclick={onhelp} aria-label="Keyboard shortcuts" aria-keyshortcuts="?">?</button>
		<ThemeSelect id="topbar-theme" />
		{#if session.user}
			<span class="user" title={session.isAdmin ? 'Administrator' : 'User'}>
				{session.user.Username}{#if session.isAdmin}<span class="role">admin</span>{/if}
			</span>
			<button class="btn" type="button" onclick={onlogout} title="Sign out" aria-label="Sign out"><Icon path={ICONS.logout} size={16} /></button>
		{/if}
	</div>
</header>

<style>
	.topbar {
		display: flex;
		align-items: center;
		gap: 12px;
		height: var(--topbar-height);
		padding: 0 16px;
		background: var(--bg-elevated);
		border-bottom: 1px solid var(--border);
	}
	.search {
		flex: 0 1 420px;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		background: var(--bg-muted);
		color: var(--fg-muted);
		cursor: pointer;
	}
	.right {
		margin-left: auto;
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.offline {
		padding: 2px 8px;
		border-radius: 999px;
		background: var(--bg-muted);
		color: var(--warn);
		font-size: 12px;
		font-weight: 600;
	}
	.user {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-weight: 600;
	}
	.role {
		padding: 0 6px;
		border-radius: 999px;
		background: var(--accent-soft);
		font-size: 11px;
		font-weight: 600;
	}
	.bell {
		position: relative;
	}
	.count {
		position: absolute;
		top: -6px;
		right: -6px;
		min-width: 18px;
		padding: 0 5px;
		border-radius: 999px;
		background: var(--danger);
		color: #fff;
		font-size: 11px;
		font-weight: 700;
		line-height: 18px;
		text-align: center;
	}
	.menu {
		display: none;
	}
	@media (max-width: 800px) {
		.menu {
			display: inline-flex;
		}
		.search span {
			display: none;
		}
		.user {
			display: none;
		}
	}
</style>
