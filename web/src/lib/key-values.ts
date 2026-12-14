// Editable key/value lists (labels, build args, log options) and their conversions.

export interface KeyValue {
	key: string;
	value: string;
}

/** Rows with a key (trimmed) as a record; empty rows are skipped. */
export function kvRecord(list: KeyValue[]): Record<string, string> {
	const out: Record<string, string> = {};
	for (const { key, value } of list) if (key.trim()) out[key.trim()] = value;
	return out;
}

export function kvFromRecord(record: Record<string, string> | null | undefined): KeyValue[] {
	return Object.entries(record ?? {}).map(([key, value]) => ({ key, value }));
}

/** Problems of a list: values without key, duplicate keys, keys failing `pattern`. */
export function kvProblems(list: KeyValue[], what: string, pattern?: RegExp): string[] {
	const problems: string[] = [];
	const seen = new Set<string>();
	list.forEach((row, i) => {
		const key = row.key.trim();
		if (!key) {
			if (row.value) problems.push(`${what} ${i + 1} has a value but no name.`);
			return;
		}
		if (/\s/.test(key) || (pattern && !pattern.test(key))) problems.push(`“${key}” is not a valid ${what.toLowerCase()} name.`);
		else if (seen.has(key)) problems.push(`${what} “${key}” is defined twice.`);
		seen.add(key);
	});
	return problems;
}

/** Splits a list typed as text: commas, spaces or newlines. */
export function splitList(text: string): string[] {
	return text
		.split(/[\s,]+/)
		.map((s) => s.trim())
		.filter(Boolean);
}
