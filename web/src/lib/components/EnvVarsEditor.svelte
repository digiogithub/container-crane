<script lang="ts">
	import type { StackEnvVar } from '#lib/api/types.ts';
	import { envProblems, parseDotEnv } from '#lib/stacks.ts';

	/** Editable list of stack environment variables, with `.env` paste import. */
	let { vars = $bindable([]) }: { vars: StackEnvVar[] } = $props();

	let pasteOpen = $state(false);
	let pasted = $state('');
	let pasteNote = $state('');
	const problems = $derived(envProblems(vars));

	function importPasted() {
		const { vars: parsed, invalid } = parseDotEnv(pasted);
		const byName = new Map(vars.map((v) => [v.name, v.value]));
		for (const v of parsed) byName.set(v.name, v.value);
		vars = [...byName].map(([name, value]) => ({ name, value }));
		pasteNote = invalid.length ? `Skipped invalid line${invalid.length > 1 ? 's' : ''} ${invalid.join(', ')}.` : '';
		pasted = '';
		pasteOpen = invalid.length > 0;
	}
</script>

<div class="envvars">
	{#each vars as v, i (i)}
		<div class="row">
			<input class="input mono" placeholder="NAME" aria-label="Variable {i + 1} name" bind:value={v.name} />
			<input class="input mono" placeholder="value" aria-label="Variable {i + 1} value" bind:value={v.value} />
			<button class="btn small" type="button" aria-label="Remove variable {i + 1}" onclick={() => (vars = vars.filter((_, j) => j !== i))}>Remove</button>
		</div>
	{/each}
	<div class="btn-row">
		<button class="btn small" type="button" onclick={() => (vars = [...vars, { name: '', value: '' }])}>Add variable</button>
		<button class="btn small" type="button" onclick={() => (pasteOpen = !pasteOpen)}>Paste .env</button>
	</div>
	{#if pasteOpen}
		<textarea class="input" rows="5" placeholder="KEY=value" bind:value={pasted} aria-label=".env content"></textarea>
		<div class="btn-row"><button class="btn small" type="button" onclick={importPasted} disabled={!pasted.trim()}>Import</button></div>
	{/if}
	{#if pasteNote}<p class="muted note">{pasteNote}</p>{/if}
	{#each problems as p (p)}<p class="form-error note">{p}</p>{/each}
</div>

<style>
	.envvars {
		display: grid;
		gap: 6px;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(120px, 1fr) minmax(160px, 2fr) auto;
		gap: 6px;
	}
	.note {
		margin: 0;
		font-size: 12.5px;
	}
</style>
