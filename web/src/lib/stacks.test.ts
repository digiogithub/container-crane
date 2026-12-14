import { describe, expect, it } from 'vitest';
import { envProblems, parseDotEnv, stackKind, stackNameProblem, stackStatus } from './stacks';

describe('stacks helpers', () => {
	it('parses .env text', () => {
		const { vars, invalid } = parseDotEnv('# comment\nA=1\nexport B = "two words"\nC=\'x=y\'\nnot valid\nA=3\n');
		expect(vars).toEqual([
			{ name: 'A', value: '3' },
			{ name: 'B', value: 'two words' },
			{ name: 'C', value: 'x=y' }
		]);
		expect(invalid).toEqual([5]);
	});

	it('validates env var lists and names', () => {
		expect(envProblems([{ name: 'A', value: '' }, { name: 'A', value: '' }, { name: '', value: 'x' }, { name: '1X', value: '' }])).toHaveLength(3);
		expect(envProblems([{ name: 'OK_1', value: 'v' }])).toEqual([]);
		expect(stackNameProblem('web-app_1')).toBeNull();
		expect(stackNameProblem('Web')).toMatch(/lowercase/);
		expect(stackNameProblem('')).toMatch(/name/);
	});

	it('labels status and kind', () => {
		expect(stackStatus({ Status: 3 })).toEqual({ label: 'deploying', tone: 'warn' });
		expect(stackStatus({ Status: 4 }).tone).toBe('danger');
		expect(stackKind({ Type: 3 })).toBe('kubernetes');
		expect(stackKind({ Type: 2 })).toBe('compose');
		expect(stackKind({ Type: 1 })).toBe('swarm');
	});
});
