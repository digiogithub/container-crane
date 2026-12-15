/** Per-user sidebar layout (collapsed sections, hidden entries), kept in the browser. */
export interface SidebarPrefs {
	/** Ids of sections whose entries are folded away. */
	collapsed: string[];
	/** Ids of entries the user removed from the menu. */
	hidden: string[];
}

export const EMPTY_PREFS: SidebarPrefs = { collapsed: [], hidden: [] };

/** Storage key: one layout per user on a shared browser. */
export const prefsKey = (user: number | null): string => `crane.sidebar.${user ?? 'anonymous'}`;

const ids = (v: unknown): string[] => (Array.isArray(v) ? [...new Set(v.filter((x): x is string => typeof x === 'string' && x.length > 0 && x.length <= 200))] : []);

/** Parses stored JSON, tolerating anything malformed. */
export function parsePrefs(raw: string | null): SidebarPrefs {
	if (!raw) return { ...EMPTY_PREFS };
	try {
		const v = JSON.parse(raw) as Partial<Record<keyof SidebarPrefs, unknown>> | null;
		return { collapsed: ids(v?.collapsed), hidden: ids(v?.hidden) };
	} catch {
		return { ...EMPTY_PREFS };
	}
}

/** `list` with `id` added or removed. */
export function toggle(list: readonly string[], id: string): string[] {
	return list.includes(id) ? list.filter((x) => x !== id) : [...list, id];
}

/** Id of a sub-page entry (sub-page ids repeat across sections, e.g. `secrets`). */
export const childId = (parent: string, child: string): string => `${parent}/${child}`;
export const projectId = (id: number): string => `project/${id}`;
