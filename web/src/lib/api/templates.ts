// App templates (from the instance's templates URL) and custom templates.
import { http, request, type RequestOptions } from './client';
import type { ResourceControl } from './types';

/** 1 container, 2 swarm stack, 3 compose stack. */
export type AppTemplateType = 1 | 2 | 3;

/** An environment variable a template asks for. */
export interface AppTemplateEnv {
	name: string;
	label?: string;
	description?: string;
	default?: string;
	/** Fixed value, not shown to the user. */
	preset?: boolean;
	select?: { text: string; value: string; default?: boolean }[];
}

export interface AppTemplate {
	id: number;
	type: AppTemplateType;
	title: string;
	description?: string;
	note?: string;
	logo?: string;
	categories?: string[];
	platform?: string;
	name?: string;
	image?: string;
	registry?: string;
	command?: string;
	network?: string;
	hostname?: string;
	privileged?: boolean;
	interactive?: boolean;
	restart_policy?: string;
	/** `"8080:80/tcp"`, `"443/tcp"`. */
	ports?: string[];
	env?: AppTemplateEnv[];
	volumes?: { container: string; bind?: string; readonly?: boolean }[];
	labels?: { name: string; value: string }[];
	repository?: { url: string; stackfile: string };
	administrator_only?: boolean;
}

export interface AppTemplates {
	version: string;
	templates: AppTemplate[];
}

/** A template variable: `{{ name }}` in the file. */
export interface TemplateVariable {
	name: string;
	label: string;
	description?: string;
	defaultValue?: string;
}

/** 1 swarm, 2 compose, 3 Kubernetes. */
export type CustomTemplateType = 1 | 2 | 3;

export interface CustomTemplate {
	Id: number;
	Title: string;
	Description: string;
	Note: string;
	Logo: string;
	/** 1 Linux, 2 Windows. */
	Platform: 1 | 2;
	Type: CustomTemplateType;
	EntryPoint: string;
	CreatedByUserId: number;
	ResourceControl: ResourceControl | null;
	Variables: TemplateVariable[] | null;
	GitConfig: { URL: string; ReferenceName: string; ConfigFilePath: string; ConfigHash?: string; TLSSkipVerify?: boolean; Authentication?: { Username: string } | null } | null;
	IsComposeFormat: boolean;
}

/** Common fields of the create and update bodies. */
export interface CustomTemplateFields {
	Title: string;
	Description: string;
	Note: string;
	Logo: string;
	Platform: 1 | 2;
	Type: CustomTemplateType;
	Variables: TemplateVariable[];
}

export interface CustomTemplateRepository {
	RepositoryURL: string;
	RepositoryReferenceName: string;
	RepositoryAuthentication: boolean;
	RepositoryUsername: string;
	RepositoryPassword: string;
	ComposeFilePathInRepository: string;
	TLSSkipVerify: boolean;
}

const GIT_TIMEOUT = 330_000;

export const appTemplates = {
	list: (options?: RequestOptions) => http.get<AppTemplates>('/api/templates', { timeout: 30_000, ...options }),
	/** Stack file of a repository-based template (cloned by the server). */
	file: (id: number) => http.post<{ FileContent: string }>(`/api/templates/${id}/file`, undefined, { timeout: GIT_TIMEOUT })
};

export const customTemplates = {
	list: (type?: CustomTemplateType, options?: RequestOptions) => http.get<CustomTemplate[]>('/api/custom_templates', { ...options, query: { type } }),
	get: (id: number) => http.get<CustomTemplate>(`/api/custom_templates/${id}`),
	file: (id: number) => http.get<{ FileContent: string }>(`/api/custom_templates/${id}/file`),
	createString: (fields: CustomTemplateFields, FileContent: string) => http.post<CustomTemplate>('/api/custom_templates/create/string', { ...fields, FileContent }),
	createFile: (fields: CustomTemplateFields, file: File) => {
		const form = new FormData();
		for (const [k, v] of Object.entries(fields)) form.append(k, k === 'Variables' ? JSON.stringify(v) : String(v));
		form.append('file', file);
		return request<CustomTemplate>('POST', '/api/custom_templates/create/file', { body: form });
	},
	createRepository: (fields: CustomTemplateFields, repo: CustomTemplateRepository) =>
		http.post<CustomTemplate>('/api/custom_templates/create/repository', { ...fields, ...repo }, { timeout: GIT_TIMEOUT }),
	/** Editor templates take `FileContent`; git templates take the repository fields. */
	update: (id: number, body: CustomTemplateFields & Partial<CustomTemplateRepository> & { FileContent?: string }) =>
		http.put<CustomTemplate>(`/api/custom_templates/${id}`, body, { timeout: GIT_TIMEOUT }),
	gitFetch: (id: number) => http.put<{ FileContent: string }>(`/api/custom_templates/${id}/git_fetch`, undefined, { timeout: GIT_TIMEOUT }),
	remove: (id: number) => http.delete(`/api/custom_templates/${id}`)
};
