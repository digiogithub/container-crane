import type { ActivityEntry } from '#lib/api/types.ts';

/** Appends an older page, dropping duplicates (entries are newest first, ids descending). */
export function mergeActivity(current: ActivityEntry[], older: ActivityEntry[]): ActivityEntry[] {
	const seen = new Set(current.map((a) => a.id));
	return [...current, ...older.filter((a) => !seen.has(a.id))];
}
