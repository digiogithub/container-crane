<script lang="ts">
	import TerminalSession from './TerminalSession.svelte';
	import { ApiError, type ApiResult } from '#lib/api/client.ts';
	import { docker, DEFAULT_SHELL, execSocketUrl } from '#lib/api/docker.ts';

	/** Interactive shell in a running container over the exec websocket bridge. */
	let { env, containerId }: { env: number; containerId: string } = $props();

	async function connect(): Promise<ApiResult<string>> {
		const created = await docker(env).createExec(containerId, DEFAULT_SHELL);
		if (!created.ok) return created;
		if (!created.data?.Id) return { ok: false, error: new ApiError('parse', 'The server returned no exec id.') };
		return { ok: true, data: execSocketUrl(env, created.data.Id) };
	}
</script>

<TerminalSession {connect} />
