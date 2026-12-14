<script lang="ts">
	import TerminalSession from '#lib/terminal/TerminalSession.svelte';
	import type { ApiResult } from '#lib/api/client.ts';
	import { kubectlShellUrl } from '#lib/api/kube.ts';
	import { envs } from '#lib/stores/environments.svelte.ts';

	async function connect(): Promise<ApiResult<string>> {
		return { ok: true, data: kubectlShellUrl(envs.selectedId ?? 0) };
	}
</script>

<svelte:head><title>kubectl shell</title></svelte:head>

<h2>kubectl shell</h2>
<p class="muted">
	A short-lived pod in this cluster runs kubectl with exactly your permissions. It is removed when you close this
	page, and after one hour at most. Starting it can take a few seconds while the image is pulled.
</p>
{#key envs.selectedId}
	<TerminalSession {connect} />
{/key}
