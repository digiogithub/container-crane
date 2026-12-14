import { kube } from '#lib/api/kube.ts';

const KEY = 'crane.k8s.namespace';

function read(): string {
	try {
		return localStorage.getItem(KEY) ?? '';
	} catch {
		return '';
	}
}

/** Namespace filter shared by the Kubernetes pages ('' = all namespaces), persisted. */
class KubeNamespace {
	current = $state<string>(typeof localStorage === 'undefined' ? '' : read());
	names = $state<string[]>([]);
	#env: number | null = null;

	async load(env: number): Promise<void> {
		this.#env = env;
		const r = await kube(env).namespaces({ quiet: true });
		if (this.#env !== env) return;
		this.names = r.ok ? (r.data?.items ?? []).map((n) => n.metadata.name).sort() : [];
		if (r.ok && this.current && !this.names.includes(this.current)) this.set('');
	}

	set(ns: string): void {
		this.current = ns;
		try {
			localStorage.setItem(KEY, ns);
		} catch {
			// ignore
		}
	}
}

export const kubeNs = new KubeNamespace();

/** Runs `fn` now and every `ms` while the page is visible; returns a stop function. */
export function poll(fn: () => void, ms = 10_000): () => void {
	fn();
	const t = setInterval(() => {
		if (document.visibilityState === 'visible') fn();
	}, ms);
	const onVisible = () => document.visibilityState === 'visible' && fn();
	document.addEventListener('visibilitychange', onVisible);
	return () => {
		clearInterval(t);
		document.removeEventListener('visibilitychange', onVisible);
	};
}
