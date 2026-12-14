<script lang="ts">
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envStatus, kindLabel } from '#lib/stores/environments.ts';
</script>

{#if envs.list.length > 0}
	<label class="sr-only" for="env-switcher">Environment</label>
	<select
		id="env-switcher"
		class="input env"
		value={envs.selectedId ?? ''}
		onchange={(e) => envs.select(Number(e.currentTarget.value))}
		title="Selected environment"
	>
		{#each envs.list as env (env.id)}
			{@const status = envStatus(envs.endpoints[env.id])}
			<option value={env.id}>{status === 'down' ? '○' : '●'} {env.name} · {kindLabel(env.kind)}</option>
		{/each}
	</select>
{:else if envs.loaded}
	<a class="muted none" href="/environments">No environments</a>
{/if}

<style>
	.env {
		max-width: 260px;
	}
	.none {
		font-size: 13px;
	}
</style>
