// Which Kubernetes objects a project covers (ADR 0019). A namespace with no picked
// resources contributes everything; otherwise only the picked workloads, their pods,
// the services and ingresses in front of them and the events about any of these.
import type { Project, ProjectResource, ProjectResourceKind } from '#lib/api/types.ts';
import type { Ingress, KubeEvent, ObjectMeta, Pod, Service } from '#lib/api/kube.ts';

export const RESOURCE_KINDS: { kind: ProjectResourceKind; label: string }[] = [
	{ kind: 'deployment', label: 'Deployment' },
	{ kind: 'statefulset', label: 'StatefulSet' },
	{ kind: 'daemonset', label: 'DaemonSet' },
	{ kind: 'cronjob', label: 'CronJob' }
];

/** A workload as the project page and editor see it. */
export interface WorkloadRef {
	kind: ProjectResourceKind;
	namespace: string;
	name: string;
	/** Labels of the pods it creates (template labels, or the selector). */
	podLabels: Record<string, string>;
}

type Scoped = Pick<Project, 'namespaces' | 'resources'>;

export function picked(p: Scoped, namespace: string): ProjectResource[] {
	return p.resources.filter((r) => r.namespace === namespace);
}

export function wholeNamespace(p: Scoped, namespace: string): boolean {
	return picked(p, namespace).length === 0;
}

export function coversWorkload(p: Scoped, w: Pick<WorkloadRef, 'kind' | 'namespace' | 'name'>): boolean {
	if (!p.namespaces.includes(w.namespace)) return false;
	const list = picked(p, w.namespace);
	return list.length === 0 || list.some((r) => r.kind === w.kind && r.name === w.name);
}

const matches = (selector: Record<string, string>, labels: Record<string, string> | undefined): boolean =>
	Object.keys(selector).length > 0 && Object.entries(selector).every(([k, v]) => labels?.[k] === v);

/** Job pods carry the job name; jobs of a cron job are named `<cronjob>-<suffix>`. */
function jobOf(meta: ObjectMeta): string | undefined {
	return meta.labels?.['batch.kubernetes.io/job-name'] ?? meta.labels?.['job-name'] ?? meta.ownerReferences?.find((o) => o.kind === 'Job')?.name;
}

/** Whether `pod` belongs to one of the covered workloads of its namespace. */
export function coversPod(p: Scoped, pod: Pod, workloads: WorkloadRef[]): boolean {
	const ns = pod.metadata.namespace ?? '';
	if (!p.namespaces.includes(ns)) return false;
	if (wholeNamespace(p, ns)) return true;
	const job = jobOf(pod.metadata);
	return workloads.some(
		(w) =>
			w.namespace === ns &&
			coversWorkload(p, w) &&
			(w.kind === 'cronjob' ? !!job && job.startsWith(`${w.name}-`) : matches(w.podLabels, pod.metadata.labels))
	);
}

/** Services whose selector reaches the pods of a covered workload. */
export function coversService(p: Scoped, svc: Service, workloads: WorkloadRef[]): boolean {
	const ns = svc.metadata.namespace ?? '';
	if (!p.namespaces.includes(ns)) return false;
	if (wholeNamespace(p, ns)) return true;
	const sel = svc.spec?.selector ?? {};
	return workloads.some((w) => w.namespace === ns && w.kind !== 'cronjob' && coversWorkload(p, w) && matches(sel, w.podLabels));
}

export function coversIngress(p: Scoped, ing: Ingress, services: Service[], workloads: WorkloadRef[]): boolean {
	const ns = ing.metadata.namespace ?? '';
	if (!p.namespaces.includes(ns)) return false;
	if (wholeNamespace(p, ns)) return true;
	const backends = new Set((ing.spec?.rules ?? []).flatMap((r) => (r.http?.paths ?? []).map((x) => x.backend?.service?.name).filter((n): n is string => !!n)));
	return services.some((s) => s.metadata.namespace === ns && backends.has(s.metadata.name) && coversService(p, s, workloads));
}

/** Events about a covered workload, its replica sets or jobs, or its pods. */
export function coversEvent(p: Scoped, e: KubeEvent, workloads: WorkloadRef[], pods: Pod[]): boolean {
	const ns = e.involvedObject?.namespace ?? e.metadata.namespace ?? '';
	if (!p.namespaces.includes(ns)) return false;
	if (wholeNamespace(p, ns)) return true;
	const kind = e.involvedObject?.kind ?? '';
	const name = e.involvedObject?.name ?? '';
	if (kind === 'Pod') return pods.some((pod) => pod.metadata.namespace === ns && pod.metadata.name === name);
	return workloads.some((w) => {
		if (w.namespace !== ns || !coversWorkload(p, w)) return false;
		const own = { deployment: 'Deployment', statefulset: 'StatefulSet', daemonset: 'DaemonSet', cronjob: 'CronJob' }[w.kind];
		if (kind === own) return name === w.name;
		if (kind === 'ReplicaSet' && w.kind === 'deployment') return name.startsWith(`${w.name}-`);
		if (kind === 'Job' && w.kind === 'cronjob') return name.startsWith(`${w.name}-`);
		return false;
	});
}
