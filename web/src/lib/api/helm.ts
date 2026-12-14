// Helm: releases of a Kubernetes environment, chart repositories and the user's repositories.
import { ApiError, http, send, type ApiResult, type RequestOptions } from './client';

/** One row of `helm list --output json`. */
export interface HelmReleaseSummary {
	name: string;
	namespace: string;
	/** Helm prints it as a string. */
	revision: string | number;
	updated: string;
	status: string;
	chart: string;
	app_version: string;
}

/** `helm status --output json` plus `values` (computed) and `manifest`. */
export interface HelmRelease {
	name: string;
	namespace: string;
	version: number;
	info?: {
		status?: string;
		first_deployed?: string;
		last_deployed?: string;
		description?: string;
		notes?: string;
	};
	chart?: { metadata?: { name?: string; version?: string; appVersion?: string; description?: string; icon?: string } };
	values?: Record<string, unknown> | null;
	manifest?: string;
}

/** One row of `helm history --output json`. */
export interface HelmRevision {
	revision: number;
	updated: string;
	status: string;
	chart: string;
	app_version: string;
	description: string;
}

/** `POST /api/endpoints/{id}/kubernetes/helm` body. */
export interface HelmInstall {
	Name: string;
	Repo: string;
	Chart: string;
	Namespace: string;
	/** YAML text. */
	Values: string;
	Version: string;
	Atomic: boolean;
}

/** A chart version in a repository index. */
export interface ChartVersion {
	name: string;
	version: string;
	appVersion?: string;
	description?: string;
	icon?: string;
	deprecated?: boolean;
	created?: string;
	keywords?: string[];
	home?: string;
}

export interface RepositoryIndex {
	apiVersion?: string;
	entries: Record<string, ChartVersion[] | null>;
}

export interface UserHelmRepository {
	Id: number;
	UserId: number;
	URL: string;
}

export interface HelmRepositories {
	GlobalRepository: string;
	UserRepositories: UserHelmRepository[] | null;
}

const LONG = 330_000;

export function helm(env: number) {
	const base = `/api/endpoints/${env}/kubernetes/helm`;
	const one = (name: string) => `${base}/${encodeURIComponent(name)}`;
	return {
		list: (namespace: string, options?: RequestOptions) => http.get<HelmReleaseSummary[]>(base, { ...options, query: { namespace: namespace || undefined }, timeout: 60_000 }),
		release: (name: string, namespace: string, revision?: number) =>
			http.get<HelmRelease>(one(name), { query: { namespace, revision }, timeout: 60_000 }),
		history: (name: string, namespace: string) => http.get<HelmRevision[]>(`${one(name)}/history`, { query: { namespace }, timeout: 60_000 }),
		install: (body: HelmInstall, dryRun = false) => http.post<HelmRelease>(base, body, { query: { dryRun: dryRun || undefined }, timeout: LONG }),
		rollback: (name: string, namespace: string, revision: number) =>
			http.post<HelmRelease>(`${one(name)}/rollback`, undefined, { query: { namespace, revision }, timeout: LONG }),
		uninstall: (name: string, namespace: string) => http.delete(one(name), { query: { namespace }, timeout: LONG })
	};
}

/** Reads a text/plain body. */
async function text(path: string, options: RequestOptions): Promise<ApiResult<string>> {
	const r = await send('GET', path, { ...options, headers: { Accept: 'text/plain' } });
	if (!r.ok) return r;
	try {
		return { ok: true, data: await r.data.text() };
	} catch (e) {
		return { ok: false, error: new ApiError('offline', `Response interrupted (${String(e)})`) };
	}
}

export const charts = {
	index: (repo: string) => http.get<RepositoryIndex>('/api/templates/helm', { query: { repo }, timeout: 60_000 }),
	info: (what: 'values' | 'readme' | 'chart', repo: string, chart: string, version: string) =>
		text(`/api/templates/helm/${what}`, { query: { repo, chart, version }, timeout: 120_000, quiet: true })
};

export const helmRepositories = {
	list: (user: number) => http.get<HelmRepositories>(`/api/users/${user}/helm/repositories`),
	add: (user: number, url: string) => http.post<UserHelmRepository>(`/api/users/${user}/helm/repositories`, { url }, { timeout: 60_000 }),
	remove: (user: number, id: number) => http.delete(`/api/users/${user}/helm/repositories/${id}`)
};
