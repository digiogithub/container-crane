import { environments as envApi } from '#lib/api/crane.ts';
import type { ApiError } from '#lib/api/client.ts';
import type { Endpoint, Environment } from '#lib/api/types.ts';
import { envFamily, pickSelected, readSelected, SELECTED_ENV_KEY, type EnvFamily } from './environments.ts';

/** Environments visible to the user, their status, and the one selected in the top bar. */
class Environments {
	list = $state<Environment[]>([]);
	endpoints = $state<Record<number, Endpoint>>({});
	loaded = $state(false);
	loading = $state(false);
	error = $state<ApiError | null>(null);
	selectedId = $state<number | null>(readSelected(typeof localStorage === 'undefined' ? undefined : localStorage));

	get selected(): Environment | null {
		return this.list.find((e) => e.id === this.selectedId) ?? null;
	}

	get selectedFamily(): EnvFamily | null {
		const s = this.selected;
		return s ? envFamily(s.kind) : null;
	}

	async refresh(): Promise<void> {
		this.loading = true;
		const [list, endpoints] = await Promise.all([envApi.list(), envApi.endpoints({ quiet: true })]);
		this.loading = false;
		if (!list.ok) {
			this.error = list.error;
			return;
		}
		this.error = null;
		this.list = list.data ?? [];
		if (endpoints.ok) this.endpoints = Object.fromEntries((endpoints.data ?? []).map((e) => [e.Id, e]));
		this.loaded = true;
		const next = pickSelected(this.list, this.selectedId);
		if (next !== this.selectedId) this.select(next);
	}

	select(id: number | null): void {
		this.selectedId = id;
		try {
			if (id == null) localStorage.removeItem(SELECTED_ENV_KEY);
			else localStorage.setItem(SELECTED_ENV_KEY, String(id));
		} catch {
			// private mode: selection lasts for this session
		}
	}

	/** Selects the first environment of `family` when the current one is of another kind. */
	ensureFamily(family: EnvFamily): void {
		if (this.selectedFamily === family) return;
		const first = this.list.find((e) => envFamily(e.kind) === family);
		if (first) this.select(first.id);
	}

	reset(): void {
		this.list = [];
		this.endpoints = {};
		this.loaded = false;
	}
}

export const envs = new Environments();
