<script lang="ts">
	import { theme } from '#lib/stores/theme.svelte.ts';
	import { THEME_PREFERENCES, type ThemePreference } from '#lib/stores/theme.ts';

	let { id = 'theme-select' }: { id?: string } = $props();
	const labels: Record<ThemePreference, string> = { system: 'System', light: 'Light', dark: 'Dark' };
</script>

<label class="sr-only" for={id}>Theme</label>
<select {id} class="input" value={theme.preference} onchange={(e) => theme.set(e.currentTarget.value as ThemePreference)}>
	{#each THEME_PREFERENCES as pref (pref)}
		<option value={pref}>{labels[pref]}</option>
	{/each}
</select>
