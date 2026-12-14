/** Result of matching a query against a text. */
export interface FuzzyMatch {
	/** Higher is better. */
	score: number;
	/** Indices in the text of the matched query characters (for highlighting). */
	positions: number[];
}

const SEPARATORS = new Set([' ', '-', '_', '/', '.', ':']);

/**
 * Subsequence fuzzy match (case-insensitive). Every query character must appear in
 * order. Consecutive matches, word starts and an early first match score higher.
 * Returns `null` when the query does not match. An empty query matches with score 0.
 */
export function fuzzyMatch(query: string, text: string): FuzzyMatch | null {
	const q = query.trim().toLowerCase();
	if (q === '') return { score: 0, positions: [] };
	const t = text.toLowerCase();
	const positions: number[] = [];
	let score = 0;
	let ti = 0;
	let prev = -2;
	for (const ch of q) {
		if (ch === ' ') continue;
		const found = t.indexOf(ch, ti);
		if (found === -1) return null;
		let bonus = 1;
		if (found === prev + 1) bonus += 5;
		const before = found === 0 ? ' ' : (t[found - 1] ?? ' ');
		if (SEPARATORS.has(before)) bonus += 4;
		if (found === 0) bonus += 3;
		score += bonus;
		positions.push(found);
		prev = found;
		ti = found + 1;
	}
	// Prefer shorter texts and earlier first matches.
	score -= (positions[0] ?? 0) * 0.1 + t.length * 0.01;
	return { score, positions };
}

/** Filters and ranks `items` by `query`; stable for equal scores. */
export function fuzzyFilter<T>(items: readonly T[], query: string, text: (item: T) => string): Array<{ item: T } & FuzzyMatch> {
	const out: Array<{ item: T; index: number } & FuzzyMatch> = [];
	items.forEach((item, index) => {
		const m = fuzzyMatch(query, text(item));
		if (m) out.push({ item, index, ...m });
	});
	out.sort((a, b) => b.score - a.score || a.index - b.index);
	return out.map(({ item, score, positions }) => ({ item, score, positions }));
}
