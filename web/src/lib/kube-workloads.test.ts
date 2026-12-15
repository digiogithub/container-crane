import { describe, expect, it } from 'vitest';
import type { CronJob, Job } from '#lib/api/kube.ts';
import { duration, jobBody, jobOwner, jobPodSelector, jobSeconds, jobState, jobsOf, lastRun, manualJob, manualJobName, selectorOf } from './kube-workloads';

const job = (name: string, extra: Partial<Job> = {}, created = '2026-12-15T10:00:00Z'): Job => ({
	metadata: { name, namespace: 'ops', uid: `u-${name}`, creationTimestamp: created, ownerReferences: [{ kind: 'CronJob', name: 'backup' }] },
	...extra
});

describe('job state', () => {
	it('follows the conditions, then the active count', () => {
		expect(jobState(job('a', { status: { conditions: [{ type: 'Complete', status: 'True' }] } }))).toBe('Succeeded');
		expect(jobState(job('a', { status: { conditions: [{ type: 'Failed', status: 'True', reason: 'BackoffLimitExceeded' }] } }))).toBe('Failed');
		expect(jobState(job('a', { status: { conditions: [{ type: 'Failed', status: 'False' }], active: 1 } }))).toBe('Running');
		expect(jobState(job('a', { spec: { suspend: true } }))).toBe('Suspended');
		expect(jobState(job('a'))).toBe('Pending');
	});

	it('measures the duration until completion, failure or now', () => {
		const start = '2026-12-15T10:00:00Z';
		expect(jobSeconds(job('a', { status: { startTime: start, completionTime: '2026-12-15T10:03:12Z' } }))).toBe(192);
		expect(jobSeconds(job('a', { status: { startTime: start, conditions: [{ type: 'Failed', status: 'True', lastTransitionTime: '2026-12-15T10:00:30Z' }] } }))).toBe(30);
		expect(jobSeconds(job('a', { status: { startTime: start } }), Date.parse('2026-12-15T11:00:00Z'))).toBe(3600);
		expect(jobSeconds(job('a'))).toBeUndefined();
		expect([45, 192, 180, 7500, 3600, 100800].map(duration)).toEqual(['45s', '3m12s', '3m', '2h5m', '1h', '1d4h']);
	});
});

describe('cron jobs and their jobs', () => {
	const cron: CronJob = {
		metadata: { name: 'backup', namespace: 'ops', uid: 'cj-1' },
		spec: { schedule: '0 3 * * *', jobTemplate: { metadata: { labels: { app: 'backup' } }, spec: { backoffLimit: 2, template: { spec: { containers: [] } } } } }
	};

	it('finds the jobs of a cron job, newest first', () => {
		const jobs = [job('backup-1', {}, '2026-12-14T03:00:00Z'), job('backup-2', {}, '2026-12-15T03:00:00Z'), { ...job('other'), metadata: { ...job('other').metadata, ownerReferences: [] } }];
		expect(jobsOf(cron, jobs).map((j) => j.metadata.name)).toEqual(['backup-2', 'backup-1']);
		expect(lastRun(cron, jobs)?.metadata.name).toBe('backup-2');
		expect(jobOwner(jobs[2]!)).toBeUndefined();
	});

	it('builds a manual job owned by the cron job', () => {
		const j = manualJob(cron, 'abcde');
		expect(j.metadata.name).toBe('backup-manual-abcde');
		expect(j.metadata.labels).toEqual({ app: 'backup' });
		expect(j.metadata.annotations).toEqual({ 'cronjob.kubernetes.io/instantiate': 'manual' });
		expect(j.metadata.ownerReferences).toEqual([{ apiVersion: 'batch/v1', kind: 'CronJob', name: 'backup', uid: 'cj-1', controller: true, blockOwnerDeletion: true }]);
		expect(j.spec).toEqual({ backoffLimit: 2, template: { spec: { containers: [] } } });
		expect(j.spec).not.toBe(cron.spec?.jobTemplate?.spec);
		expect((jobBody(j) as { metadata: Record<string, unknown> }).metadata).not.toHaveProperty('uid');
	});

	it('keeps manual job names within 63 characters', () => {
		const name = manualJobName(`${'a'.repeat(50)}-b-${'c'.repeat(10)}`, 'xyz12');
		expect(name.length).toBeLessThanOrEqual(63);
		expect(name.endsWith('-manual-xyz12')).toBe(true);
		expect(manualJobName(`${'a'.repeat(49)}-bbbb`, 'xyz12')).toBe(`${'a'.repeat(49)}-manual-xyz12`);
	});
});

describe('selectors', () => {
	it('joins match labels', () => {
		expect(selectorOf({ app: 'db', tier: 'data' })).toBe('app=db,tier=data');
		expect(selectorOf(undefined)).toBe('');
	});

	it('selects job pods by controller uid', () => {
		expect(jobPodSelector(job('a', { spec: { template: { metadata: { labels: { 'batch.kubernetes.io/controller-uid': 'x1' } } } } }))).toBe('batch.kubernetes.io/controller-uid=x1');
		expect(jobPodSelector(job('a', { spec: { template: { metadata: { labels: { 'controller-uid': 'x2' } } } } }))).toBe('controller-uid=x2');
		expect(jobPodSelector(job('a'))).toBe('job-name=a');
	});
});
