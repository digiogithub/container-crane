<script lang="ts">
	import ThemeSelect from '#lib/components/ThemeSelect.svelte';
	import { settings } from '#lib/stores/settings.svelte.ts';
</script>

<svelte:head><title>Settings · container-crane</title></svelte:head>

<div class="page-header"><h1>Settings</h1></div>

<section class="card">
	<h2>Appearance</h2>
	<div class="field">
		<label for="settings-theme">Theme</label>
		<ThemeSelect id="settings-theme" />
	</div>
</section>

<section class="card">
	<h2>Terminal</h2>
	<div class="field">
		<input
			id="ghostty"
			type="checkbox"
			checked={settings.terminalEngine === 'ghostty'}
			onchange={(e) => (settings.terminalEngine = e.currentTarget.checked ? 'ghostty' : 'xterm')}
		/>
		<label for="ghostty">Experimental terminal engine (ghostty-web)</label>
	</div>
	<p class="muted">The default engine is xterm.js. ghostty-web is pre-1.0: some keyboard shortcuts and copy/paste may misbehave, and in-terminal search is unavailable.</p>
</section>

<style>
	section {
		margin-bottom: 16px;
		max-width: 720px;
	}
	h2 {
		margin: 0 0 12px;
		font-size: 15px;
	}
	.field {
		display: flex;
		align-items: center;
		gap: 10px;
	}
</style>
