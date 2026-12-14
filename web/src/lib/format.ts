/** `1536` → `1.5 KB` (binary units, as Docker shows sizes). */
export function bytes(n: number | null | undefined): string {
	if (n == null || !Number.isFinite(n)) return '';
	const units = ['B', 'KB', 'MB', 'GB', 'TB'];
	let v = n;
	let i = 0;
	while (Math.abs(v) >= 1024 && i < units.length - 1) {
		v /= 1024;
		i++;
	}
	return `${v >= 10 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** Compact age, e.g. `5m`, `3h`, `12d`. Numbers are Unix seconds. */
export function age(timestamp: string | number | null | undefined, now = Date.now()): string {
	if (timestamp == null || timestamp === '') return '';
	const t = typeof timestamp === 'number' ? timestamp * 1000 : Date.parse(timestamp);
	if (!Number.isFinite(t)) return '';
	const s = Math.max(0, Math.floor((now - t) / 1000));
	if (s < 60) return `${s}s`;
	if (s < 3600) return `${Math.floor(s / 60)}m`;
	if (s < 86400) return `${Math.floor(s / 3600)}h`;
	return `${Math.floor(s / 86400)}d`;
}

/** Local date and time; numbers are Unix seconds. */
export function dateTime(timestamp: string | number | null | undefined): string {
	if (timestamp == null || timestamp === '' || timestamp === 0) return '';
	const t = typeof timestamp === 'number' ? timestamp * 1000 : Date.parse(timestamp);
	if (!Number.isFinite(t) || t <= 0) return '';
	return new Date(t).toLocaleString();
}

export function shortId(id: string): string {
	return id.replace(/^sha256:/, '').slice(0, 12);
}
