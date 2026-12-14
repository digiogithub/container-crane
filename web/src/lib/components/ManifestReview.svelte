<script lang="ts">
	import { untrack } from 'svelte';
	import Badge from './Badge.svelte';
	import ManifestDiff from './ManifestDiff.svelte';
	import { describeError, executePlan, reviewPlan, type Review, type StepResult } from '#lib/api/kube-apply.ts';
	import { diffStatus, type DiffStatus } from '#lib/manifest-diff.ts';
	import type { PlanItem } from '#lib/kube-app.ts';

	/**
	 * Review before applying: the server validates every object (dry run), each object
	 * shows the diff between the live state and the result, then Apply runs the plan.
	 */
	interface Props {
		env: number;
		items: PlanItem[];
		/** Default namespace of the dry run. */
		namespace: string;
		applyLabel?: string;
		onapplied?: (results: StepResult[]) => void;
		oncancel?: () => void;
	}
	let { env, items, namespace, applyLabel = 'Apply', onapplied, oncancel }: Props = $props();

	let review = $state<Review | null>(null);
	let error = $state<string | null>(null);
	let loading = $state(true);
	let applying = $state(false);
	let results = $state<StepResult[] | null>(null);
	let mode = $state<'unified' | 'split'>('unified');

	$effect(() => {
		const plan = items;
		const ns = namespace;
		loading = true;
		error = null;
		review = null;
		results = null;
		let stale = false;
		void untrack(() => reviewPlan(env, plan, ns)).then(
			(r) => {
				if (stale) return;
				loading = false;
				if (r.ok) review = r.data;
				else error = describeError(r.error);
			},
			(e: unknown) => {
				if (stale) return;
				loading = false;
				error = `The diff could not be computed: ${String(e)}`;
			}
		);
		return () => (stale = true);
	});

	const STATUS: Record<DiffStatus, { label: string; tone: 'ok' | 'warn' | 'danger' | 'muted' | 'info' }> = {
		create: { label: 'Create', tone: 'ok' },
		update: { label: 'Update', tone: 'info' },
		delete: { label: 'Delete', tone: 'danger' },
		unchanged: { label: 'Unchanged', tone: 'muted' }
	};

	const changes = $derived(review ? review.items.filter((i) => !i.diff || diffStatus(i.diff) !== 'unchanged').length : 0);

	async function apply() {
		if (!review) return;
		applying = true;
		const r = await executePlan(env, items);
		applying = false;
		results = r;
		onapplied?.(r);
	}

	const failed = $derived(results?.find((r) => r.error));
</script>

<section class="review" aria-label="Review changes" aria-busy={loading}>
	<div class="head">
		<h2>Review changes</h2>
		<div class="mode" role="radiogroup" aria-label="Diff layout">
			<label><input type="radio" name="diff-mode" value="unified" bind:group={mode} /> Unified</label>
			<label><input type="radio" name="diff-mode" value="split" bind:group={mode} /> Side by side</label>
		</div>
	</div>

	{#if loading}
		<p class="muted" aria-live="polite">Validating with the cluster and computing the diff…</p>
	{:else if error}
		<p class="form-error" role="alert">{error}</p>
	{:else if review}
		{#if !review.valid}
			<p class="form-error" role="alert">The cluster rejected some objects in the dry run. Fix them before applying.</p>
		{/if}
		{#each review.items as it, i (i)}
			{@const status = it.diff ? STATUS[diffStatus(it.diff)] : null}
			<article class="object">
				<header>
					{#if status}<Badge tone={status.tone}>{status.label}</Badge>{/if}
					<strong class="mono">{it.kind}/{it.name}</strong>
					{#if it.namespace}<span class="muted small">in {it.namespace}</span>{/if}
					{#if it.check}
						{#if it.check.valid}<Badge tone="ok">Dry run passed</Badge>{:else}<Badge tone="danger">Dry run failed</Badge>{/if}
					{/if}
					{#if it.action.startsWith('ingress')}<span class="muted small">written through the ingress API (class policy applies)</span>{/if}
				</header>
				{#if it.check && !it.check.valid}<p class="form-error">{it.check.error ?? 'Rejected by the cluster.'}</p>{/if}
				{#if it.previewError}<p class="muted small">The server preview failed ({it.previewError}); the diff shows the manifest as written.</p>{/if}
				{#if it.diff}<ManifestDiff diff={it.diff} {mode} label="Diff of {it.kind} {it.name}" />{/if}
			</article>
		{/each}

		{#if results}
			<ul class="results" aria-live="polite">
				{#each results as r, i (i)}
					<li class:bad={!!r.error}>
						{r.error ? '✗' : '✓'}
						{r.item.action === 'delete' ? 'Delete' : 'Apply'}
						{r.item.kind}/{r.item.name}{#if r.error}: {describeError(r.error)}{/if}
					</li>
				{/each}
			</ul>
		{/if}

		<div class="btn-row">
			{#if !results || failed}
				<button class="btn primary" type="button" disabled={!review.valid || applying || changes === 0} onclick={apply}>
					{applying ? 'Applying…' : changes === 0 ? 'Nothing to apply' : applyLabel}
				</button>
			{/if}
			{#if oncancel}<button class="btn" type="button" onclick={oncancel} disabled={applying}>{results && !failed ? 'Close' : 'Back'}</button>{/if}
		</div>
	{/if}
</section>

<style>
	.review {
		display: grid;
		gap: 12px;
	}
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 8px;
	}
	h2 {
		margin: 0;
		font-size: 15px;
	}
	.mode {
		display: flex;
		gap: 12px;
	}
	.mode label {
		display: inline-flex;
		align-items: center;
		gap: 4px;
	}
	.object {
		display: grid;
		gap: 6px;
	}
	.object header {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	.object p {
		margin: 0;
	}
	.results {
		margin: 0;
		padding-left: 0;
		list-style: none;
		font-size: 13px;
	}
	.results .bad {
		color: var(--danger);
	}
</style>
