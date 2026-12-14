import { describe, expect, it } from 'vitest';
import {
	actionMethod,
	dayBound,
	emptyFilters,
	exportFileName,
	isFailedResult,
	isMcpAction,
	logQuery,
	matchesResult,
	mergeActivity,
	queryKey
} from './activity';

const e = (id: number) => ({ id, ts: id, username: 'u', action: 'a', target: 't', environment_id: null, result: 'ok' });

describe('mergeActivity', () => {
	it('appends older entries without duplicates', () => {
		expect(mergeActivity([e(9), e(8)], [e(8), e(7)]).map((x) => x.id)).toEqual([9, 8, 7]);
	});
});

describe('log filters', () => {
	it('leaves empty filters out', () => {
		expect(logQuery(emptyFilters(), 'activity')).toEqual({});
		expect(logQuery({ ...emptyFilters(), search: '   ' }, 'auth')).toEqual({});
	});

	it('maps every activity filter', () => {
		const q = logQuery({ user: ' ana ', environment: '3', from: '2026-12-01', to: '2026-12-14', search: ' stacks ', result: 'failure' }, 'activity');
		expect(q).toEqual({
			user: 'ana',
			environmentId: 3,
			since: new Date(2026, 11, 1).getTime() / 1000,
			until: new Date(2026, 11, 15).getTime() / 1000 - 1,
			search: 'stacks'
		});
	});

	it('drops the environment from the sign-in log and sends the result', () => {
		expect(logQuery({ ...emptyFilters(), environment: '3', result: 'failure' }, 'auth')).toEqual({ result: 'failure' });
		expect(logQuery({ ...emptyFilters(), search: 'github', result: 'success' }, 'auth')).toEqual({ search: 'github', result: 'success' });
		expect(logQuery({ ...emptyFilters(), result: 'success' }, 'activity')).toEqual({});
	});

	it('ignores malformed days and environments', () => {
		expect(dayBound('2026-1-1', false)).toBeUndefined();
		expect(dayBound('', true)).toBeUndefined();
		expect(logQuery({ ...emptyFilters(), environment: 'x', from: 'yesterday' }, 'activity')).toEqual({});
	});

	it('handles month ends in the until bound', () => {
		expect(dayBound('2026-12-31', true)).toBe(new Date(2027, 0, 1).getTime() / 1000 - 1);
	});

	it('builds a stable key', () => {
		expect(queryKey({ search: 'a b', user: 'x', since: undefined })).toBe('search=a+b&user=x');
		expect(queryKey({ user: 'x', search: 'a b' })).toBe(queryKey({ search: 'a b', user: 'x' }));
	});
});

describe('log rows', () => {
	it('detects MCP actions', () => {
		expect(isMcpAction('POST (mcp)')).toBe(true);
		expect(isMcpAction('POST')).toBe(false);
		expect(actionMethod('DELETE (mcp)')).toBe('DELETE');
		expect(actionMethod('PUT')).toBe('PUT');
	});

	it('detects failures', () => {
		expect(isFailedResult('200')).toBe(false);
		expect(isFailedResult('204')).toBe(false);
		expect(isFailedResult('302')).toBe(false);
		expect(isFailedResult('403')).toBe(true);
		expect(isFailedResult('500')).toBe(true);
		expect(isFailedResult('success')).toBe(false);
		expect(isFailedResult('ok')).toBe(false);
		expect(isFailedResult('failure')).toBe(true);
	});

	it('filters sign-ins by result', () => {
		expect(matchesResult('failure', 'all')).toBe(true);
		expect(matchesResult('failure', 'failure')).toBe(true);
		expect(matchesResult('success', 'failure')).toBe(false);
	});
});

describe('export file names', () => {
	const today = new Date(2026, 11, 14);
	it('stamps the server name with today', () => {
		expect(exportFileName('activity.csv', 'x.csv', { from: '', to: '' }, today)).toBe('activity-2026-12-14.csv');
	});
	it('stamps the date range', () => {
		expect(exportFileName('auth-log.csv', 'x.csv', { from: '2026-12-01', to: '2026-12-10' }, today)).toBe('auth-log-2026-12-01_2026-12-10.csv');
		expect(exportFileName('auth-log.csv', 'x.csv', { from: '2026-12-01', to: '' }, today)).toBe('auth-log-2026-12-01_2026-12-14.csv');
		expect(exportFileName('auth-log.csv', 'x.csv', { from: '', to: '2026-12-10' }, today)).toBe('auth-log-start_2026-12-10.csv');
	});
	it('falls back and never keeps a path', () => {
		expect(exportFileName(null, 'activity.csv', { from: '', to: '' }, today)).toBe('activity-2026-12-14.csv');
		expect(exportFileName('../../etc/log', 'activity.csv', { from: 'bad', to: '' }, today)).toBe('log-2026-12-14.csv');
	});
});
