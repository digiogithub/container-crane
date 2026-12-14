// Pure Helm helpers: repository indexes, versions, release names and states.
import type { ChartVersion, HelmRepositories, RepositoryIndex } from '#lib/api/helm.ts';

export interface ChartSummary {
	name: string;
	/** Newest version first. */
	versions: ChartVersion[];
	latest: ChartVersion;
}

/** Splits a version into comparable parts: numeric core, then the pre-release (sorts before the release). */
function versionParts(v: string): { core: number[]; pre: string | null } {
	const clean = v.trim().replace(/^v/i, '').split('+', 1)[0]!;
	const dash = clean.indexOf('-');
	const core = (dash < 0 ? clean : clean.slice(0, dash)).split('.').map((n) => (/^\d+$/.test(n) ? Number(n) : NaN));
	return { core, pre: dash < 0 ? null : clean.slice(dash + 1) };
}

/** Semantic-version comparison (`a < b` → negative); non-numeric parts compare as text. */
export function compareVersions(a: string, b: string): number {
	const pa = versionParts(a);
	const pb = versionParts(b);
	const n = Math.max(pa.core.length, pb.core.length);
	for (let i = 0; i < n; i++) {
		const x = pa.core[i] ?? 0;
		const y = pb.core[i] ?? 0;
		if (Number.isNaN(x) || Number.isNaN(y)) {
			const c = a.localeCompare(b, undefined, { numeric: true });
			if (c) return c;
			continue;
		}
		if (x !== y) return x - y;
	}
	if (pa.pre === pb.pre) return 0;
	if (pa.pre === null) return 1;
	if (pb.pre === null) return -1;
	return pa.pre.localeCompare(pb.pre, undefined, { numeric: true });
}

/** Charts of a repository index, by name, each with its versions newest first. */
export function chartList(index: RepositoryIndex | null | undefined): ChartSummary[] {
	const out: ChartSummary[] = [];
	for (const [name, entries] of Object.entries(index?.entries ?? {})) {
		const versions = (entries ?? []).filter((v): v is ChartVersion => !!v && typeof v.version === 'string');
		if (!versions.length) continue;
		versions.sort((a, b) => compareVersions(b.version, a.version));
		out.push({ name, versions, latest: versions[0]! });
	}
	return out.sort((a, b) => a.name.localeCompare(b.name));
}

/** Charts whose name, description or keywords contain every word of `query`. */
export function filterCharts(list: ChartSummary[], query: string): ChartSummary[] {
	const words = query.toLowerCase().split(/\s+/).filter(Boolean);
	if (!words.length) return list;
	return list.filter((c) => {
		const hay = [c.name, c.latest.description ?? '', ...(c.latest.keywords ?? [])].join(' ').toLowerCase();
		return words.every((w) => hay.includes(w));
	});
}

export interface RepoOption {
	url: string;
	label: string;
	global: boolean;
}

/** The repositories the server accepts for this user: the global one, then the user's own. */
export function repoOptions(repos: HelmRepositories | null | undefined): RepoOption[] {
	const out: RepoOption[] = [];
	const seen = new Set<string>();
	const add = (url: string, global: boolean) => {
		const u = url.trim();
		if (!u || seen.has(u)) return;
		seen.add(u);
		out.push({ url: u, label: global ? `${u} (global)` : u, global });
	};
	if (repos?.GlobalRepository) add(repos.GlobalRepository, true);
	for (const r of repos?.UserRepositories ?? []) add(r.URL, false);
	return out;
}

/** Release names: DNS-1123, at most 53 characters (Helm's limit). */
export function releaseNameProblem(name: string): string | null {
	if (!name) return 'Give the release a name.';
	if (name.length > 53) return 'Release names have at most 53 characters.';
	if (!/^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$/.test(name)) return 'Use lowercase letters, digits, “-” and “.”, starting and ending with a letter or digit.';
	return null;
}

/** A default release name from a chart name. */
export function defaultReleaseName(chart: string): string {
	return chart
		.toLowerCase()
		.replace(/[^a-z0-9.-]+/g, '-')
		.replace(/^[^a-z0-9]+|[^a-z0-9]+$/g, '')
		.slice(0, 53);
}

export type Tone = 'ok' | 'warn' | 'danger' | 'muted' | 'info';

export function releaseStatusTone(status: string | undefined): Tone {
	const s = (status ?? '').toLowerCase();
	if (s === 'deployed') return 'ok';
	if (s === 'failed') return 'danger';
	if (s.startsWith('pending') || s === 'uninstalling') return 'warn';
	if (s === 'superseded' || s === 'uninstalled') return 'muted';
	return 'info';
}

/** `nginx-ingress-1.2.3` → `{name: 'nginx-ingress', version: '1.2.3'}` (Helm's `chart` column). */
export function splitChartRef(chart: string): { name: string; version: string } {
	const m = /^(.+?)-(v?\d+(?:\.\d+)*(?:[-+][0-9A-Za-z.+-]*)?)$/.exec(chart.trim());
	return m ? { name: m[1]!, version: m[2]! } : { name: chart.trim(), version: '' };
}

/**
 * Parses Helm's timestamps: RFC 3339 (`status`, `history`) and Go's default format of
 * `helm list` (`2024-05-01 10:20:30.123456789 +0000 UTC`). Returns epoch ms or NaN.
 */
export function parseHelmTime(text: string | null | undefined): number {
	if (!text) return NaN;
	const go = /^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}:\d{2})(\.\d+)? ([+-])(\d{2})(\d{2})/.exec(text.trim());
	if (go) {
		const frac = go[3] ? go[3].slice(0, 4) : '';
		return Date.parse(`${go[1]}T${go[2]}${frac}${go[4]}${go[5]}:${go[6]}`);
	}
	return Date.parse(text);
}
