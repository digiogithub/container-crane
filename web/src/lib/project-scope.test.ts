import { describe, expect, it } from 'vitest';
import { coversEvent, coversIngress, coversPod, coversWorkload, type WorkloadRef } from './project-scope.ts';
import type { Ingress, KubeEvent, Pod, Service } from './api/kube.ts';

const project = {
	namespaces: ['shop', 'tools'],
	resources: [
		{ namespace: 'shop', kind: 'deployment' as const, name: 'web' },
		{ namespace: 'shop', kind: 'cronjob' as const, name: 'backup' }
	]
};
const workloads: WorkloadRef[] = [
	{ kind: 'deployment', namespace: 'shop', name: 'web', podLabels: { app: 'web' } },
	{ kind: 'deployment', namespace: 'shop', name: 'db', podLabels: { app: 'db' } },
	{ kind: 'cronjob', namespace: 'shop', name: 'backup', podLabels: {} },
	{ kind: 'deployment', namespace: 'tools', name: 'any', podLabels: { app: 'any' } }
];
const pod = (ns: string, name: string, labels: Record<string, string>): Pod => ({ metadata: { name, namespace: ns, uid: name, labels } });

describe('project scope', () => {
	it('keeps picked workloads, and everything in namespaces without picks', () => {
		expect(workloads.filter((w) => coversWorkload(project, w)).map((w) => w.name)).toEqual(['web', 'backup', 'any']);
		expect(coversWorkload(project, { kind: 'deployment', namespace: 'other', name: 'web' })).toBe(false);
	});

	it('matches pods by labels and cron job pods by job name', () => {
		expect(coversPod(project, pod('shop', 'web-1', { app: 'web', pod: 'x' }), workloads)).toBe(true);
		expect(coversPod(project, pod('shop', 'db-1', { app: 'db' }), workloads)).toBe(false);
		expect(coversPod(project, pod('shop', 'backup-29001-abc', { 'batch.kubernetes.io/job-name': 'backup-29001' }), workloads)).toBe(true);
		expect(coversPod(project, pod('shop', 'backupx-1-a', { 'job-name': 'backupx-1' }), workloads)).toBe(false);
		expect(coversPod(project, pod('tools', 'whatever', {}), workloads)).toBe(true);
	});

	it('keeps ingresses in front of picked workloads', () => {
		const svc = (name: string, selector: Record<string, string>): Service => ({ metadata: { name, namespace: 'shop', uid: name }, spec: { selector } });
		const services = [svc('web', { app: 'web' }), svc('db', { app: 'db' })];
		const ing = (backend: string): Ingress => ({
			metadata: { name: backend, namespace: 'shop', uid: backend },
			spec: { rules: [{ host: `${backend}.example.com`, http: { paths: [{ backend: { service: { name: backend } } }] } }] }
		});
		expect(coversIngress(project, ing('web'), services, workloads)).toBe(true);
		expect(coversIngress(project, ing('db'), services, workloads)).toBe(false);
	});

	it('keeps events about picked workloads, their replica sets and pods', () => {
		const ev = (kind: string, name: string): KubeEvent => ({ metadata: { name: `${name}.1`, namespace: 'shop', uid: name }, involvedObject: { kind, name, namespace: 'shop' } });
		const pods = [pod('shop', 'web-1', { app: 'web' })];
		expect(coversEvent(project, ev('ReplicaSet', 'web-5d9f'), workloads, pods)).toBe(true);
		expect(coversEvent(project, ev('Deployment', 'db'), workloads, pods)).toBe(false);
		expect(coversEvent(project, ev('Pod', 'web-1'), workloads, pods)).toBe(true);
		expect(coversEvent(project, ev('Job', 'backup-29001'), workloads, pods)).toBe(true);
	});
});
