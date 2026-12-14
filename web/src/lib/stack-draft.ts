// Hands a stack file from a template to the stack create form (survives a reload of that page).
import type { StackEnvVar } from '#lib/api/types.ts';

const KEY = 'crane.stack-draft';

export interface StackDraft {
	family: 'docker' | 'kubernetes';
	/** Docker drafts to deploy as a Swarm stack (`docker stack deploy`). */
	swarm?: boolean;
	name: string;
	file: string;
	env: StackEnvVar[];
	/** Shown above the form, e.g. "From template WordPress". */
	source: string;
}

type Store = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

function storage(): Store | undefined {
	try {
		return typeof sessionStorage === 'undefined' ? undefined : sessionStorage;
	} catch {
		return undefined;
	}
}

let memory: StackDraft | null = null;

/** Stores the draft; the stack form picks it up with `?draft=1`. */
export function setStackDraft(draft: StackDraft, store: Store | undefined = storage()): void {
	memory = draft;
	try {
		store?.setItem(KEY, JSON.stringify(draft));
	} catch {
		// keep the in-memory copy
	}
}

/** Reads the pending draft (kept until replaced, so a reload shows it again). */
export function readStackDraft(store: Store | undefined = storage()): StackDraft | null {
	try {
		const raw = store?.getItem(KEY);
		if (raw) {
			const d = JSON.parse(raw) as Partial<StackDraft>;
			if ((d.family === 'docker' || d.family === 'kubernetes') && typeof d.file === 'string')
				return { family: d.family, swarm: d.family === 'docker' && d.swarm === true, name: d.name ?? '', file: d.file, env: Array.isArray(d.env) ? d.env : [], source: d.source ?? '' };
		}
	} catch {
		// fall back to memory
	}
	return memory;
}

export function clearStackDraft(store: Store | undefined = storage()): void {
	memory = null;
	try {
		store?.removeItem(KEY);
	} catch {
		// ignore
	}
}

/** A stack name from a template title (compose project rules). */
export function stackNameFrom(title: string): string {
	return title
		.toLowerCase()
		.replace(/[^a-z0-9_-]+/g, '-')
		.replace(/^[^a-z0-9]+|-+$/g, '')
		.slice(0, 63);
}
