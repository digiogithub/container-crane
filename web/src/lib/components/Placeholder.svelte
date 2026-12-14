<script lang="ts">
	let { title, description }: { title: string; description: string } = $props();
</script>

<svelte:head><title>{title} · container-crane</title></svelte:head>

<div class="page-header"><h1>{title}</h1></div>
<div class="card">
	<p>{description}</p>
	<p class="muted">Not implemented yet. See <code>docs/roadmap.md</code>.</p>
</div>
