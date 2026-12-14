import { describe, expect, it } from 'vitest';
import { chartList, compareVersions, defaultReleaseName, filterCharts, parseHelmTime, releaseNameProblem, releaseStatusTone, repoOptions, splitChartRef } from './helm';

describe('helm helpers', () => {
	it('compares versions semantically', () => {
		expect(compareVersions('1.10.0', '1.9.3')).toBeGreaterThan(0);
		expect(compareVersions('v2.0.0', '2.0.0')).toBe(0);
		expect(compareVersions('1.0.0-rc.1', '1.0.0')).toBeLessThan(0);
		expect(compareVersions('1.0.0-rc.2', '1.0.0-rc.10')).toBeLessThan(0);
		expect(compareVersions('1.2', '1.2.1')).toBeLessThan(0);
	});

	it('lists charts with versions newest first', () => {
		const list = chartList({
			entries: {
				zeta: [{ name: 'zeta', version: '0.1.0' }],
				alpha: [
					{ name: 'alpha', version: '1.9.0', description: 'old' },
					{ name: 'alpha', version: '1.10.0', description: 'A web server', keywords: ['http'] }
				],
				empty: [],
				nulls: null
			}
		});
		expect(list.map((c) => c.name)).toEqual(['alpha', 'zeta']);
		expect(list[0]!.versions.map((v) => v.version)).toEqual(['1.10.0', '1.9.0']);
		expect(list[0]!.latest.description).toBe('A web server');
		expect(filterCharts(list, 'HTTP').map((c) => c.name)).toEqual(['alpha']);
		expect(filterCharts(list, '  ')).toHaveLength(2);
		expect(chartList(null)).toEqual([]);
	});

	it('offers the global repository and the user repositories only', () => {
		expect(
			repoOptions({
				GlobalRepository: 'https://charts.example.com',
				UserRepositories: [
					{ Id: 1, UserId: 2, URL: 'https://mine.example.com' },
					{ Id: 2, UserId: 2, URL: 'https://charts.example.com' }
				]
			})
		).toEqual([
			{ url: 'https://charts.example.com', label: 'https://charts.example.com (global)', global: true },
			{ url: 'https://mine.example.com', label: 'https://mine.example.com', global: false }
		]);
		expect(repoOptions({ GlobalRepository: '', UserRepositories: null })).toEqual([]);
	});

	it('validates release names', () => {
		expect(releaseNameProblem('my-app.v1')).toBeNull();
		expect(releaseNameProblem('')).toMatch(/name/);
		expect(releaseNameProblem('My-App')).toMatch(/lowercase/);
		expect(releaseNameProblem('app-')).toMatch(/lowercase/);
		expect(releaseNameProblem('a'.repeat(54))).toMatch(/53/);
		expect(defaultReleaseName('Nginx_Ingress')).toBe('nginx-ingress');
	});

	it('maps states, chart columns and timestamps', () => {
		expect(releaseStatusTone('deployed')).toBe('ok');
		expect(releaseStatusTone('failed')).toBe('danger');
		expect(releaseStatusTone('pending-upgrade')).toBe('warn');
		expect(releaseStatusTone('superseded')).toBe('muted');
		expect(splitChartRef('nginx-ingress-4.10.1')).toEqual({ name: 'nginx-ingress', version: '4.10.1' });
		expect(splitChartRef('app-1.0.0-rc.1')).toEqual({ name: 'app', version: '1.0.0-rc.1' });
		expect(splitChartRef('weird')).toEqual({ name: 'weird', version: '' });
		expect(parseHelmTime('2024-05-01 10:20:30.123456789 +0200 CEST')).toBe(Date.parse('2024-05-01T08:20:30.123Z'));
		expect(parseHelmTime('2024-05-01T10:20:30Z')).toBe(Date.parse('2024-05-01T10:20:30Z'));
		expect(parseHelmTime('')).toBeNaN();
	});
});
