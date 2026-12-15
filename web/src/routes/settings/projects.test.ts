import { describe, expect, it } from 'vitest';
import { formatLinks, parseLinks } from './projects.ts';

describe('project links', () => {
	it('round-trips label | url lines', () => {
		const links = [
			{ label: 'App', url: 'https://app.example.com' },
			{ label: 'CI | jobs', url: 'https://ci.example.com/x' }
		];
		expect(parseLinks(formatLinks(links))).toEqual(links);
	});

	it('uses the host as label and skips blank lines', () => {
		expect(parseLinks('\nhttps://repo.example.com/a\n\n')).toEqual([{ label: 'repo.example.com/a', url: 'https://repo.example.com/a' }]);
	});

	it('refuses other schemes', () => {
		expect(parseLinks('Bad | javascript:alert(1)')).toBe('Line 1: the link must be an http(s) URL.');
	});
});
