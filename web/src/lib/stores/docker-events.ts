import { followJson } from '#lib/api/stream.ts';
import { dockerBase, type DockerEvent } from '#lib/api/docker.ts';

export type LiveState = 'connecting' | 'live' | 'reconnecting' | 'failed';

/** Calls `fn` at most once per `ms`, after the last call (trailing debounce). */
export function debounce(fn: () => void, ms: number): { (): void; cancel(): void } {
	let t: ReturnType<typeof setTimeout> | null = null;
	const call = () => {
		if (t) clearTimeout(t);
		t = setTimeout(() => {
			t = null;
			fn();
		}, ms);
	};
	call.cancel = () => {
		if (t) clearTimeout(t);
		t = null;
	};
	return call;
}

/**
 * Follows the Docker events stream of `env` and calls `onChange` (debounced) when an
 * event of one of `types` (`container`, `image`, `volume`, `network`) arrives.
 */
export function watchDockerEvents(env: number, types: string[], onChange: () => void, onState?: (s: LiveState) => void, ms = 400): () => void {
	const refresh = debounce(onChange, ms);
	onState?.('connecting');
	const filters = encodeURIComponent(JSON.stringify({ type: types }));
	const handle = followJson<DockerEvent>(
		`${dockerBase(env)}/events?filters=${filters}`,
		(ev) => {
			if (types.includes(ev.Type)) refresh();
		},
		(state) => {
			onState?.(state);
			// Catch up on anything missed while disconnected.
			if (state === 'live') refresh();
		},
		{ timeout: 0 }
	);
	return () => {
		refresh.cancel();
		handle.stop();
	};
}
