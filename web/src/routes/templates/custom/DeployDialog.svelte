<script lang="ts">
	import { goto } from '$app/navigation';
	import Modal from '#lib/components/Modal.svelte';
	import { customTemplates, type CustomTemplate } from '#lib/api/templates.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';
	import { envFamily } from '#lib/stores/environments.ts';
	import { customTemplateFamily, isSwarmCustomTemplate, missingVariables, normalizeVariables, substituteVariables, variableDefaults } from '#lib/templates.ts';
	import { setStackDraft, stackNameFrom } from '#lib/stack-draft.ts';

	/** Asks for the template's variables, then opens the stack form with the substituted file. */
	let { template = $bindable() }: { template: CustomTemplate | null } = $props();

	let open = $state(false);
	let file = $state<string | null>(null);
	let values = $state<Record<string, string>>({});
	let error = $state<string | null>(null);

	const vars = $derived(normalizeVariables(template?.Variables));
	const family = $derived(template ? customTemplateFamily(template.Type) : null);
	const available = $derived(!!family && envs.list.some((e) => envFamily(e.kind) === family));

	$effect(() => {
		const t = template;
		if (!t) return;
		open = true;
		file = null;
		error = null;
		values = variableDefaults(normalizeVariables(t.Variables));
		if (!customTemplateFamily(t.Type)) return;
		void customTemplates.file(t.Id).then((r) => {
			if (t !== template) return;
			if (r.ok) file = r.data?.FileContent ?? '';
			else error = `Could not read the template file: ${r.error.text}`;
		});
	});

	function deploy(e: SubmitEvent) {
		e.preventDefault();
		if (!template || !family || file == null) return;
		const missing = missingVariables(vars, values);
		if (missing.length) return void (error = `Give a value for: ${missing.join(', ')}.`);
		setStackDraft({ family, swarm: isSwarmCustomTemplate(template.Type), name: stackNameFrom(template.Title), file: substituteVariables(file, values), env: [], source: `From custom template ${template.Title}` });
		envs.ensureFamily(family);
		open = false;
		void goto('/stacks/new?draft=1');
	}
</script>

<Modal bind:open title="Deploy {template?.Title ?? ''}" onclose={() => (template = null)}>
	{#if template}
		{#if !family}
			<p class="form-error">This template type cannot be deployed.</p>
		{:else if !available}
			<p class="form-error">There is no {family === 'kubernetes' ? 'Kubernetes' : 'Docker'} environment to deploy this template to.</p>
		{:else}
			{#if template.Note}<pre class="note">{template.Note}</pre>{/if}
			<form id="deploy-template" class="form" onsubmit={deploy}>
				{#each vars as v (v.name)}
					<label
						>{v.label} <span class="mono hint">{v.name}</span>
						{#if v.description}<span class="hint">{v.description}</span>{/if}
						<input class="input" bind:value={values[v.name]} />
					</label>
				{:else}
					<p class="muted">This template has no variables.</p>
				{/each}
				<p class="muted">
					Opens the {family === 'kubernetes' ? 'Kubernetes' : isSwarmCustomTemplate(template.Type) ? 'Swarm' : 'compose'} stack form with the file; review it, then deploy.{isSwarmCustomTemplate(template.Type)
						? ' It needs a Swarm manager environment.'
						: ''}
				</p>
				{#if file == null && !error}<p class="muted">Reading the file…</p>{/if}
				{#if error}<p class="form-error" role="alert">{error}</p>{/if}
			</form>
		{/if}
	{/if}
	{#snippet actions()}
		<button class="btn" type="button" onclick={() => (open = false)}>Cancel</button>
		{#if family && available}<button class="btn primary" type="submit" form="deploy-template" disabled={file == null}>Continue</button>{/if}
	{/snippet}
</Modal>

<style>
	.note {
		white-space: pre-wrap;
		font-size: 12px;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: var(--radius);
		max-height: 160px;
		overflow: auto;
	}
</style>
