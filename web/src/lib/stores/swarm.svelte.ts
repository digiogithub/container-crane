import { swarm as swarmApi } from '#lib/api/swarm.ts';
import { swarmMembership, type SwarmMembership } from '#lib/swarm.ts';

export type SwarmProbe = { state: 'loading' } | { state: 'ready'; membership: SwarmMembership } | { state: 'error'; message: string };

/**
 * Swarm membership of Docker environments (from `GET /info`), cached per environment.
 * Pages call `ensure(env)`; navigation reads `isManager(env)`.
 */
class SwarmStore {
	byEnv = $state<Record<number, SwarmProbe>>({});

	probe(env: number | null | undefined): SwarmProbe | undefined {
		return env == null ? undefined : this.byEnv[env];
	}

	isManager(env: number | null | undefined): boolean {
		const p = this.probe(env);
		return p?.state === 'ready' && p.membership.manager;
	}

	membership(env: number | null | undefined): SwarmMembership | null {
		const p = this.probe(env);
		return p?.state === 'ready' ? p.membership : null;
	}

	/** Probes `env` once (again with `force`). Resolves with the membership, or null on error. */
	async ensure(env: number, force = false): Promise<SwarmMembership | null> {
		const current = this.byEnv[env];
		if (current && !force) {
			if (current.state === 'ready') return current.membership;
			if (current.state === 'loading') return this.#pending.get(env) ?? null;
		}
		const run = (async () => {
			this.byEnv = { ...this.byEnv, [env]: { state: 'loading' } };
			const r = await swarmApi(env).info({ quiet: true });
			if (!r.ok) {
				this.byEnv = { ...this.byEnv, [env]: { state: 'error', message: r.error.text } };
				return null;
			}
			const membership = swarmMembership(r.data);
			this.byEnv = { ...this.byEnv, [env]: { state: 'ready', membership } };
			return membership;
		})();
		this.#pending.set(env, run);
		try {
			return await run;
		} finally {
			this.#pending.delete(env);
		}
	}

	reset(): void {
		this.byEnv = {};
	}

	#pending = new Map<number, Promise<SwarmMembership | null>>();
}

export const swarmStore = new SwarmStore();
