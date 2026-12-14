<script lang="ts">
	import type { CustomTemplateFields } from '#lib/api/templates.ts';
	import { CUSTOM_TEMPLATE_TYPES } from '#lib/templates.ts';

	/** Common fields of a custom template, including its variables. */
	let { fields = $bindable(), lockType = false }: { fields: CustomTemplateFields; lockType?: boolean } = $props();

	function addVariable() {
		fields.Variables = [...fields.Variables, { name: '', label: '', description: '', defaultValue: '' }];
	}
</script>

<div class="grid">
	<label>Title <input class="input" required maxlength="200" bind:value={fields.Title} /></label>
	<label
		>Type
		<select class="input" bind:value={fields.Type} disabled={lockType}>
			{#each CUSTOM_TEMPLATE_TYPES as t (t.type)}<option value={t.type}>{t.label}{t.type === 1 ? ' (cannot be deployed yet)' : ''}</option>{/each}
		</select>
	</label>
	<label
		>Platform
		<select class="input" bind:value={fields.Platform}>
			<option value={1}>Linux</option>
			<option value={2}>Windows</option>
		</select>
	</label>
	<label class="wide">Description <input class="input" required bind:value={fields.Description} /></label>
	<label class="wide">Logo URL <span class="hint">Optional, http(s).</span> <input class="input mono" bind:value={fields.Logo} placeholder="https://example.com/logo.png" /></label>
	<label class="wide">Note <span class="hint">Shown when deploying (plain text).</span> <textarea class="input" rows="2" bind:value={fields.Note}></textarea></label>
</div>

<fieldset>
	<legend class="label">Variables</legend>
	<p class="hint">
		Write <code class="mono">{'{{ NAME }}'}</code> in the file; whoever deploys the template is asked for a value, substituted before deploying.
	</p>
	{#each fields.Variables as v, i (i)}
		<div class="var">
			<input class="input mono" placeholder="NAME" aria-label="Variable {i + 1} name" bind:value={v.name} />
			<input class="input" placeholder="Label" aria-label="Variable {i + 1} label" bind:value={v.label} />
			<input class="input" placeholder="Description" aria-label="Variable {i + 1} description" bind:value={v.description} />
			<input class="input mono" placeholder="Default value" aria-label="Variable {i + 1} default value" bind:value={v.defaultValue} />
			<button class="btn small" type="button" aria-label="Remove variable {i + 1}" onclick={() => (fields.Variables = fields.Variables.filter((_, j) => j !== i))}>Remove</button>
		</div>
	{/each}
	<div class="btn-row"><button class="btn small" type="button" onclick={addVariable}>Add variable</button></div>
</fieldset>

<style>
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
		gap: 12px;
	}
	.wide {
		grid-column: 1 / -1;
	}
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
		display: grid;
		gap: 6px;
	}
	.label {
		font-weight: 600;
		font-size: 13px;
		padding: 0;
	}
	.hint {
		margin: 0;
	}
	.var {
		display: grid;
		grid-template-columns: minmax(100px, 1fr) minmax(110px, 1fr) minmax(140px, 2fr) minmax(110px, 1fr) auto;
		gap: 6px;
	}
	@media (max-width: 800px) {
		.var {
			grid-template-columns: 1fr 1fr;
		}
	}
</style>
