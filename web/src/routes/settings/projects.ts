import type { Project } from '#lib/api/types.ts';

type Link = Project['links'][number];

/** Links as edited in the form: one `Label | URL` per line. */
export function formatLinks(links: Link[]): string {
	return links.map((l) => `${l.label} | ${l.url}`).join('\n');
}

/** Parses the form text; returns an error message for a bad line. */
export function parseLinks(text: string): Link[] | string {
	const out: Link[] = [];
	for (const [i, raw] of text.split('\n').entries()) {
		const line = raw.trim();
		if (!line) continue;
		const at = line.lastIndexOf('|');
		const label = at < 0 ? '' : line.slice(0, at).trim();
		const url = (at < 0 ? line : line.slice(at + 1)).trim();
		if (!/^https?:\/\//i.test(url)) return `Line ${i + 1}: the link must be an http(s) URL.`;
		out.push({ label: label || url.replace(/^https?:\/\//i, ''), url });
	}
	return out;
}
