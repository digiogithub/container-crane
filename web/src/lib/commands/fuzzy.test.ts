import { describe, expect, it } from 'vitest';
import { fuzzyFilter, fuzzyMatch } from './fuzzy';

describe('fuzzyMatch', () => {
	it('matches subsequences case-insensitively', () => {
		expect(fuzzyMatch('dkr', 'Docker')?.positions).toEqual([0, 3, 5]);
		expect(fuzzyMatch('DOCK', 'go to docker')).not.toBeNull();
	});

	it('rejects out-of-order characters', () => {
		expect(fuzzyMatch('rd', 'Docker')).toBeNull();
		expect(fuzzyMatch('xyz', 'Dashboard')).toBeNull();
	});

	it('treats an empty query as a match', () => {
		expect(fuzzyMatch('  ', 'anything')).toEqual({ score: 0, positions: [] });
	});

	it('prefers consecutive and word-start matches', () => {
		const contiguous = fuzzyMatch('stack', 'Stacks')!.score;
		const scattered = fuzzyMatch('stack', 'Settings: theme and clock')!.score;
		expect(contiguous).toBeGreaterThan(scattered);
	});
});

describe('fuzzyFilter', () => {
	const items = ['Go to Settings', 'Go to Stacks', 'Go to Dashboard', 'Toggle theme'];

	it('filters and ranks', () => {
		const result = fuzzyFilter(items, 'stk', (s) => s).map((r) => r.item);
		expect(result[0]).toBe('Go to Stacks');
		expect(result).not.toContain('Go to Dashboard');
	});

	it('keeps the original order for an empty query', () => {
		expect(fuzzyFilter(items, '', (s) => s).map((r) => r.item)).toEqual(items);
	});
});
