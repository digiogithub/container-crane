// Incremental log search: see LastSearch.

/**
 * The last search, so a repeated query (the viewer searches again after every flush)
 * only scans the lines appended since: stored lines never change, evictions shift the
 * indices by the number of dropped lines.
 */
export interface LastSearch {
	key: string;
	indices: Uint32Array;
	/** Buffer length and dropped count when it ran. */
	len: number;
	dropped: number;
}

/** Extends `prev` with the matches among lines appended since. */
export function incremental(
	prev: LastSearch,
	len: number,
	dropped: number,
	searchFrom: (start: number) => Uint32Array
): Uint32Array | null {
	const shift = dropped - prev.dropped;
	if (shift < 0 || len + shift < prev.len) return null;
	const start = Math.max(0, prev.len - shift);
	let keep = 0;
	while (keep < prev.indices.length && prev.indices[keep]! < shift) keep++;
	const fresh = searchFrom(start);
	const out = new Uint32Array(prev.indices.length - keep + fresh.length);
	for (let i = keep; i < prev.indices.length; i++) out[i - keep] = prev.indices[i]! - shift;
	out.set(fresh, prev.indices.length - keep);
	return out;
}
