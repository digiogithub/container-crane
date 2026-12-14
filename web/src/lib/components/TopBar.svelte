<script lang="ts">
	import { formatKeys } from '#lib/commands/shortcuts.ts';
	import ThemeSelect from './ThemeSelect.svelte';

	interface Props {
		online: boolean;
		onpalette: () => void;
		onhelp: () => void;
		onmenu: () => void;
	}
	let { online, onpalette, onhelp, onmenu }: Props = $props();
</script>

<header class="topbar">
	<button class="btn menu" type="button" aria-label="Toggle navigation" onclick={onmenu}>☰</button>
	<button class="search" type="button" onclick={onpalette} aria-keyshortcuts="Control+K Meta+K">
		<span>Search or run a command…</span>
		<kbd>{formatKeys('mod+k')}</kbd>
	</button>
	<div class="right">
		{#if !online}
			<span class="offline" role="status">Offline</span>
		{/if}
		<button class="btn" type="button" onclick={onhelp} aria-label="Keyboard shortcuts" aria-keyshortcuts="?">?</button>
		<ThemeSelect id="topbar-theme" />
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
	.menu {
		display: none;
	}
	@media (max-width: 800px) {
		.menu {
			display: inline-flex;
		}
	}
</style>
