// Applying Kubernetes objects with a preview: dry run (per-object validation by the
// server), live vs. resulting object diff (computed in the diff worker), then apply.
import { http, request, type ApiError, type ApiResult } from './client';
import { kubeBase } from './kube';
import { FIELD_MANAGER, manifestText, type PlanItem } from '#lib/kube-app.ts';
import type { LineDiff } from '#lib/manifest-diff.ts';
import { diffObjects } from '#lib/workers/diff-client.ts';

/** One object of `POST /api/kubernetes/{id}/manifests/dry_run`. */
export interface DryRunObject {
	apiVersion: string;
	kind: string;
	name: string;
	namespace: string;
	valid: boolean;
	error?: string | null;
}

export interface DryRunResult {
	valid: boolean;
	results: DryRunObject[];
}

/** An ingress class as `GET /api/kubernetes/{id}/ingresscontrollers` returns it. */
export interface IngressController {
	Name: string;
	ClassName: string;
	Type: string;
	Availability: boolean;
	New: boolean;
	Used: boolean;
	Blocked: boolean;
	BlockedNamespaces: string[];
}

export interface IngressControllerWrite {
	Name: string;
	ClassName: string;
	Type: string;
	Availability: boolean;
}

/** CPU in millicores, memory in bytes. */
export interface ResourceAmount {
	cpu: number;
	memory: number;
}

/** Whether namespace quotas may add up to more than the cluster's capacity. */
export interface ResourceOvercommit {
	enabled: boolean;
	/** Share of the capacity kept for the system when over-commit is off. */
	reservePercent: number;
	capacity: ResourceAmount;
	/** Sum of every namespace quota. */
	assigned: ResourceAmount;
}

export interface StorageClass {
	metadata: { name: string; annotations?: Record<string, string> };
	provisioner?: string;
	reclaimPolicy?: string;
	volumeBindingMode?: string;
	allowVolumeExpansion?: boolean;
}

/** Whether a storage class carries the default-class annotation. */
export function isDefaultStorageClass(sc: StorageClass): boolean {
	const a = sc.metadata.annotations ?? {};
	return a['storageclass.kubernetes.io/is-default-class'] === 'true' || a['storageclass.beta.kubernetes.io/is-default-class'] === 'true';
}

export interface ReviewedItem extends PlanItem {
	/** Server validation of the object (absent for deletions). */
	check?: DryRunObject;
	/** The object in the cluster now (null when it does not exist). */
	live: unknown;
	diff: LineDiff | null;
	/** Why the preview could not be computed with the server (the diff then uses the manifest as written). */
	previewError?: string;
}

export interface Review {
	items: ReviewedItem[];
	/** True when every object passed the server's dry run. */
	valid: boolean;
}

/** Text for an error, with a clear sentence for permission refusals. */
export function describeError(e: ApiError): string {
	if (e.kind === 'forbidden') return `Permission denied: ${e.text}`;
	return e.text;
}

const quiet = { quiet: true, timeout: 30_000 } as const;
const applyQuery = (dryRun: boolean) => ({ fieldManager: FIELD_MANAGER, force: 'true', ...(dryRun ? { dryRun: 'All' } : {}) });

export function helper(env: number) {
	const base = `/api/kubernetes/${env}`;
	return {
		dryRun: (manifest: string, namespace: string) => http.post<DryRunResult>(`${base}/manifests/dry_run`, { manifest, namespace }, quiet),
		createIngress: (ns: string, body: unknown) => http.post<null>(`${base}/namespaces/${encodeURIComponent(ns)}/ingresses`, body, quiet),
		updateIngress: (ns: string, body: unknown) => http.put<null>(`${base}/namespaces/${encodeURIComponent(ns)}/ingresses`, body, quiet),
		/** Ingress classes with their availability (environment-wide, or in `ns`). */
		ingressControllers: (options: { namespace?: string; allowedOnly?: boolean } = {}) =>
			http.get<IngressController[]>(options.namespace ? `${base}/namespaces/${encodeURIComponent(options.namespace)}/ingresscontrollers` : `${base}/ingresscontrollers`, {
				...quiet,
				query: options.allowedOnly ? { allowedOnly: 'true' } : undefined
			}),
		/** Sets which classes may be used environment-wide (needs environment management). */
		updateIngressControllers: (items: IngressControllerWrite[]) => http.put<null>(`${base}/ingresscontrollers`, items, quiet),
		storageClasses: () => http.get<{ items: StorageClass[] }>(`${base}/storage_classes`, quiet),
		/** Makes `name` the only default storage class (needs environment management). */
		resourceOvercommit: () => http.get<ResourceOvercommit>(`${base}/resource_overcommit`, quiet),
		/** Allows or limits quota over-commit (needs environment management). */
		setResourceOvercommit: (enabled: boolean, reservePercent: number) => http.put<ResourceOvercommit>(`${base}/resource_overcommit`, { enabled, reservePercent }, quiet),
		setDefaultStorageClass: (name: string) => http.put<null>(`${base}/storage_classes/${encodeURIComponent(name)}/default`, undefined, quiet)
	};
}

/** Server-side apply (or its dry run) of one object through the Kubernetes proxy. */
export function applyObject(env: number, path: string, object: unknown, dryRun = false): Promise<ApiResult<unknown>> {
	return request<unknown>('PATCH', `${kubeBase(env)}${path}`, {
		...quiet,
		query: applyQuery(dryRun),
		body: JSON.stringify(object),
		headers: { 'Content-Type': 'application/apply-patch+yaml' }
	});
}

/** Replaces one object (PUT; `metadata.resourceVersion` makes it fail on a concurrent change). */
export function replaceObject(env: number, path: string, object: unknown, dryRun = false): Promise<ApiResult<unknown>> {
	return http.put<unknown>(`${kubeBase(env)}${path}`, object, { ...quiet, query: dryRun ? { dryRun: 'All' } : undefined });
}

/** The live object, or null when it does not exist. */
export async function liveObject(env: number, path: string): Promise<ApiResult<unknown>> {
	const r = await http.get<unknown>(`${kubeBase(env)}${path}`, quiet);
	if (!r.ok && r.error.kind === 'not_found') return { ok: true, data: null };
	return r;
}

/**
 * Validates `items` with the server's dry run and computes, per object, the diff
 * between the live object and what applying would produce. Fails as a whole when the
 * dry run request itself is refused (403, invalid manifest).
 */
export async function reviewPlan(env: number, items: PlanItem[], namespace: string): Promise<ApiResult<Review>> {
	const objects = items.filter((i) => i.object).map((i) => i.object);
	let checks: DryRunObject[] = [];
	if (objects.length) {
		const r = await helper(env).dryRun(manifestText(objects), namespace);
		if (!r.ok) return r;
		checks = r.data?.results ?? [];
	}
	let ci = 0;
	const reviewed = await Promise.all(
		items.map(async (it): Promise<ReviewedItem> => {
			const check = it.object ? checks[ci++] : undefined;
			const live = await liveObject(env, it.path);
			if (!live.ok) return { ...it, check, live: null, diff: null, previewError: describeError(live.error) };
			let next: unknown = null;
			let previewError: string | undefined;
			if (it.object) {
				const p = it.action === 'replace' ? await replaceObject(env, it.path, it.object, true) : await applyObject(env, it.path, it.object, true);
				if (p.ok) next = p.data;
				else {
					next = it.object;
					previewError = describeError(p.error);
				}
			}
			return { ...it, check, live: live.data, diff: await diffObjects(live.data, next), previewError };
		})
	);
	const valid = reviewed.every((r) => !r.object || r.check?.valid === true);
	return { ok: true, data: { items: reviewed, valid } };
}

export interface StepResult {
	item: PlanItem;
	error?: ApiError;
}

/** Applies the plan in order; stops at the first failure. */
export async function executePlan(env: number, items: PlanItem[]): Promise<StepResult[]> {
	const out: StepResult[] = [];
	const h = helper(env);
	for (const it of items) {
		let r: ApiResult<unknown>;
		switch (it.action) {
			case 'apply':
				r = await applyObject(env, it.path, it.object);
				break;
			case 'replace':
				r = await replaceObject(env, it.path, it.object);
				break;
			case 'delete':
				r = await http.delete<unknown>(`${kubeBase(env)}${it.path}`, quiet);
				break;
			case 'ingress-create':
				r = await h.createIngress(it.namespace, it.body);
				break;
			case 'ingress-update':
				r = await h.updateIngress(it.namespace, it.body);
				break;
		}
		if (!r.ok) {
			out.push({ item: it, error: r.error });
			break;
		}
		out.push({ item: it });
	}
	return out;
}
