import { projects as projectApi } from '#lib/api/crane.ts';
import type { Project } from '#lib/api/types.ts';

/** Projects the signed-in user can open (ADR 0018), listed in the sidebar. */
class ProjectStore {
	list = $state<Project[]>([]);
	#loadedFor: number | null = null;

	/** Loads the list for `user` (again when the user changes or with `force`). */
	async load(user: number | null, force = false): Promise<void> {
		if (user == null) {
			this.list = [];
			this.#loadedFor = null;
			return;
		}
		if (!force && this.#loadedFor === user) return;
		this.#loadedFor = user;
		const r = await projectApi.list({ quiet: true });
		this.list = r.ok ? (r.data ?? []) : [];
	}

	refresh(): Promise<void> {
		return this.load(this.#loadedFor, true);
	}
}

export const projectStore = new ProjectStore();
