// Pure helpers of the StatefulSet, CronJob and Job pages.
import type { CronJob, Job, OwnerReference } from '#lib/api/kube.ts';

export type JobState = 'Running' | 'Succeeded' | 'Failed' | 'Suspended' | 'Pending';

function condition(job: Job, type: string): { lastTransitionTime?: string; reason?: string } | undefined {
	return job.status?.conditions?.find((c) => c.type === type && c.status === 'True');
}

/** State of a Job as `kubectl get jobs` reports it. */
export function jobState(job: Job): JobState {
	if (condition(job, 'Complete')) return 'Succeeded';
	if (condition(job, 'Failed')) return 'Failed';
	if (condition(job, 'Suspended') || job.spec?.suspend) return 'Suspended';
	if ((job.status?.active ?? 0) > 0) return 'Running';
	return 'Pending';
}

export function jobTone(state: JobState): 'ok' | 'warn' | 'danger' | 'muted' | 'info' {
	return state === 'Succeeded' ? 'ok' : state === 'Failed' ? 'danger' : state === 'Running' ? 'info' : state === 'Suspended' ? 'muted' : 'warn';
}

/** Why a failed Job failed (`BackoffLimitExceeded`, `DeadlineExceeded`…). */
export function jobFailure(job: Job): string | undefined {
	return condition(job, 'Failed')?.reason;
}

/** Seconds from start to completion or failure (or to `now` while it runs). */
export function jobSeconds(job: Job, now = Date.now()): number | undefined {
	const start = Date.parse(job.status?.startTime ?? '');
	if (!Number.isFinite(start)) return undefined;
	const endIso = job.status?.completionTime ?? condition(job, 'Failed')?.lastTransitionTime;
	const end = endIso ? Date.parse(endIso) : now;
	return Number.isFinite(end) ? Math.max(0, Math.round((end - start) / 1000)) : undefined;
}

/** Compact duration: `45s`, `3m12s`, `2h5m`, `1d4h`. */
export function duration(seconds: number | undefined): string {
	if (seconds == null) return '';
	if (seconds < 60) return `${seconds}s`;
	if (seconds < 3600) return `${Math.floor(seconds / 60)}m${seconds % 60 ? `${seconds % 60}s` : ''}`;
	if (seconds < 86400) {
		const m = Math.floor((seconds % 3600) / 60);
		return `${Math.floor(seconds / 3600)}h${m ? `${m}m` : ''}`;
	}
	const h = Math.floor((seconds % 86400) / 3600);
	return `${Math.floor(seconds / 86400)}d${h ? `${h}h` : ''}`;
}

export function completions(job: Job): string {
	return `${job.status?.succeeded ?? 0}/${job.spec?.completions ?? 1}`;
}

/** The CronJob that controls a Job, if any. */
export function jobOwner(job: Job): string | undefined {
	return job.metadata.ownerReferences?.find((o) => o.kind === 'CronJob')?.name;
}

/** Jobs a CronJob created, newest first. */
export function jobsOf(cronJob: CronJob, jobs: Job[]): Job[] {
	return jobs
		.filter((j) => j.metadata.namespace === cronJob.metadata.namespace && jobOwner(j) === cronJob.metadata.name)
		.sort((a, b) => (b.metadata.creationTimestamp ?? '').localeCompare(a.metadata.creationTimestamp ?? ''));
}

/** The newest Job of a CronJob that has finished, or is still running. */
export function lastRun(cronJob: CronJob, jobs: Job[]): Job | undefined {
	return jobsOf(cronJob, jobs)[0];
}

/** Label selector (`a=b,c=d`) of a workload's `matchLabels`; empty when there is none. */
export function selectorOf(matchLabels: Record<string, string> | undefined): string {
	return Object.entries(matchLabels ?? {})
		.map(([k, v]) => `${k}=${v}`)
		.join(',');
}

/** Selector of a Job's pods: the controller uid label (current and legacy name). */
export function jobPodSelector(job: Job): string {
	const labels = job.spec?.template?.metadata?.labels ?? {};
	if (labels['batch.kubernetes.io/controller-uid']) return `batch.kubernetes.io/controller-uid=${labels['batch.kubernetes.io/controller-uid']}`;
	if (labels['controller-uid']) return `controller-uid=${labels['controller-uid']}`;
	return `job-name=${job.metadata.name}`;
}

/** Name of a manually started Job: `<cronjob>-manual-<suffix>`, within the 63-character label limit. */
export function manualJobName(cronJob: string, suffix: string): string {
	const tail = `-manual-${suffix}`;
	return `${cronJob.slice(0, 63 - tail.length).replace(/-+$/, '')}${tail}`;
}

/** A Job built from a CronJob's template, owned by it, as `kubectl create job --from=cronjob/…` does. */
export function manualJob(cronJob: CronJob, suffix = Math.random().toString(36).slice(2, 7)): Job {
	const template = cronJob.spec?.jobTemplate ?? {};
	const owner: OwnerReference = {
		apiVersion: 'batch/v1',
		kind: 'CronJob',
		name: cronJob.metadata.name,
		uid: cronJob.metadata.uid,
		controller: true,
		blockOwnerDeletion: true
	};
	return {
		apiVersion: 'batch/v1',
		kind: 'Job',
		metadata: {
			name: manualJobName(cronJob.metadata.name, suffix),
			namespace: cronJob.metadata.namespace,
			uid: '',
			labels: template.metadata?.labels,
			annotations: { ...template.metadata?.annotations, 'cronjob.kubernetes.io/instantiate': 'manual' },
			ownerReferences: [owner]
		},
		// A JSON copy: rows can be reactive proxies, which structuredClone refuses.
		spec: JSON.parse(JSON.stringify(template.spec ?? {})) as Job['spec']
	};
}

/** The Job without the empty `uid` the type requires, ready to POST. */
export function jobBody(job: Job): unknown {
	const metadata: Partial<Job['metadata']> = { ...job.metadata };
	delete metadata.uid;
	return { ...job, metadata };
}
