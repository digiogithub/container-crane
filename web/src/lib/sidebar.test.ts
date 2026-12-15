import { describe, expect, it } from 'vitest';
import { childId, parsePrefs, prefsKey, toggle } from './sidebar.ts';

describe('sidebar prefs', () => {
	it('parses stored layouts and ignores junk', () => {
		expect(parsePrefs(null)).toEqual({ collapsed: [], hidden: [] });
		expect(parsePrefs('not json')).toEqual({ collapsed: [], hidden: [] });
		expect(parsePrefs('{"collapsed":["docker","docker",3],"hidden":"x"}')).toEqual({ collapsed: ['docker'], hidden: [] });
	});

	it('toggles ids', () => {
		expect(toggle(['a'], 'b')).toEqual(['a', 'b']);
		expect(toggle(['a', 'b'], 'a')).toEqual(['b']);
	});

	it('keys layouts by user and sub-pages by section', () => {
		expect(prefsKey(4)).toBe('crane.sidebar.4');
		expect(childId('kubernetes', 'secrets')).not.toBe(childId('docker', 'secrets'));
	});
});
