// Views of the manifest line diffs computed by crane-wasm in the diff worker
// (`#lib/workers/diff-client.ts`): side-by-side pairing, change navigation, summaries.

/** One unified row: `c` context, `a` added, `d` removed, `h` hunk header. Line numbers are 1-based, 0 = absent. */
export interface DiffRow {
	k: 'c' | 'a' | 'd' | 'h';
	o: number;
	n: number;
	s: string;
}

export interface LineDiff {
	rows: DiffRow[];
	added: number;
	removed: number;
	oldLines: number;
	newLines: number;
}

/** One side of a side-by-side row (absent when the line only exists on the other side). */
export interface Cell {
	line: number;
	text: string;
	kind: 'c' | 'a' | 'd';
}

/** A side-by-side row: a hunk header, or a pair of cells. */
export type SplitRow = { hunk: string } | { left: Cell | null; right: Cell | null };

/**
 * Pairs unified rows for a side-by-side view: each run of removed lines is matched
 * with the run of added lines that follows it, line by line.
 */
export function toSplit(rows: DiffRow[]): SplitRow[] {
	const out: SplitRow[] = [];
	let dels: DiffRow[] = [];
	let adds: DiffRow[] = [];
	const flush = () => {
		for (let j = 0; j < Math.max(dels.length, adds.length); j++) {
			const d = dels[j];
			const a = adds[j];
			out.push({ left: d ? { line: d.o, text: d.s, kind: 'd' } : null, right: a ? { line: a.n, text: a.s, kind: 'a' } : null });
		}
		dels = [];
		adds = [];
	};
	for (const r of rows) {
		if (r.k === 'd') {
			// A removal after additions starts a new run.
			if (adds.length) flush();
			dels.push(r);
			continue;
		}
		if (r.k === 'a') {
			adds.push(r);
			continue;
		}
		flush();
		if (r.k === 'h') out.push({ hunk: r.s });
		else out.push({ left: { line: r.o, text: r.s, kind: 'c' }, right: { line: r.n, text: r.s, kind: 'c' } });
	}
	flush();
	return out;
}

/** Whether a row (unified or split) is part of a change. */
export function isChange(row: DiffRow | SplitRow): boolean {
	if ('k' in row) return row.k === 'a' || row.k === 'd';
	if ('hunk' in row) return false;
	return row.left?.kind === 'd' || row.right?.kind === 'a';
}

/** Indices where a run of changed rows starts (targets of "next/previous change"). */
export function changeStarts(rows: (DiffRow | SplitRow)[]): number[] {
	const out: number[] = [];
	let prev = false;
	rows.forEach((r, i) => {
		const c = isChange(r);
		if (c && !prev) out.push(i);
		prev = c;
	});
	return out;
}

/** The change start after (`dir` 1) or before (-1) `from`, wrapping around; -1 when there is none. */
export function nextChange(starts: number[], from: number, dir: 1 | -1): number {
	if (!starts.length) return -1;
	if (dir === 1) return starts.find((s) => s > from) ?? starts[0] ?? -1;
	return starts.findLast((s) => s < from) ?? starts[starts.length - 1] ?? -1;
}

/** What applying does to an object. */
export type DiffStatus = 'create' | 'delete' | 'update' | 'unchanged';

export function diffStatus(d: LineDiff): DiffStatus {
	if (d.oldLines === 0 && d.newLines > 0) return 'create';
	if (d.newLines === 0 && d.oldLines > 0) return 'delete';
	return d.added || d.removed ? 'update' : 'unchanged';
}

/** `+3 −1` style summary. */
export function diffSummary(d: LineDiff): string {
	return `+${d.added} −${d.removed}`;
}
