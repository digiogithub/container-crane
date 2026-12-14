<script lang="ts">
	import type { KeyValue } from '#lib/key-values.ts';

	/** Editable list of key/value rows (labels, build arguments, options). */
	interface Props {
		rows: KeyValue[];
		/** Singular noun for buttons and labels, e.g. "label". */
		noun?: string;
		keyPlaceholder?: string;
		valuePlaceholder?: string;
	}
	let { rows = $bindable([]), noun = 'entry', keyPlaceholder = 'name', valuePlaceholder = 'value' }: Props = $props();
</script>

<div class="kv">
	{#each rows as row, i (i)}
		<div class="row">
			<input class="input mono" placeholder={keyPlaceholder} aria-label="{noun} {i + 1} name" bind:value={row.key} />
			<input class="input mono" placeholder={valuePlaceholder} aria-label="{noun} {i + 1} value" bind:value={row.value} />
			<button class="btn small" type="button" aria-label="Remove {noun} {i + 1}" onclick={() => (rows = rows.filter((_, j) => j !== i))}>Remove</button>
		</div>
	{/each}
	<div class="btn-row">
		<button class="btn small" type="button" onclick={() => (rows = [...rows, { key: '', value: '' }])}>Add {noun}</button>
	</div>
</div>

<style>
	.kv {
		display: grid;
		gap: 6px;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(120px, 1fr) minmax(160px, 2fr) auto;
		gap: 6px;
	}
</style>
