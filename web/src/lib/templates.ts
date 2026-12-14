// Pure helpers for app and custom templates: search, variables, deploy pre-fill.
import type { StackEnvVar } from '#lib/api/types.ts';
import type { AppTemplate, CustomTemplateType, TemplateVariable } from '#lib/api/templates.ts';

export const APP_TEMPLATE_TYPES: Record<number, string> = { 1: 'container', 2: 'swarm stack', 3: 'compose stack' };

export const CUSTOM_TEMPLATE_TYPES: { type: CustomTemplateType; label: string }[] = [
	{ type: 2, label: 'Compose' },
	{ type: 3, label: 'Kubernetes' },
	{ type: 1, label: 'Swarm' }
];

export function customTypeLabel(type: number): string {
	return CUSTOM_TEMPLATE_TYPES.find((t) => t.type === type)?.label ?? `type ${type}`;
}

/** Where a custom template deploys: the Docker (compose or Swarm) or Kubernetes stack form. */
export function customTemplateFamily(type: number): 'docker' | 'kubernetes' | null {
	return type === 1 || type === 2 ? 'docker' : type === 3 ? 'kubernetes' : null;
}

/** Templates deployed as Swarm stacks: custom type 1, app template type 2. */
export const isSwarmCustomTemplate = (type: number): boolean => type === 1;
export const isSwarmAppTemplate = (type: number): boolean => type === 2;

/** Sorted, de-duplicated categories of a template list. */
export function templateCategories(list: Pick<AppTemplate, 'categories'>[]): string[] {
	const set = new Set<string>();
	for (const t of list) for (const c of t.categories ?? []) if (c.trim()) set.add(c.trim());
	return [...set].sort((a, b) => a.localeCompare(b));
}

/** Templates matching every word of `query` (title, description, image, categories) and the category. */
export function filterTemplates<T extends Pick<AppTemplate, 'title' | 'description' | 'categories' | 'image'>>(list: T[], query: string, category: string): T[] {
	const words = query.toLowerCase().split(/\s+/).filter(Boolean);
	return list.filter((t) => {
		if (category && !(t.categories ?? []).some((c) => c.trim() === category)) return false;
		const hay = [t.title, t.description ?? '', t.image ?? '', ...(t.categories ?? [])].join(' ').toLowerCase();
		return words.every((w) => hay.includes(w));
	});
}

// ---------------------------------------------------------------------------
// Variables

const VAR_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Variables of a template as stored (tolerates `null` and partial objects). */
export function normalizeVariables(raw: unknown): TemplateVariable[] {
	if (!Array.isArray(raw)) return [];
	return raw
		.filter((v): v is Record<string, unknown> => !!v && typeof v === 'object' && typeof (v as { name?: unknown }).name === 'string')
		.map((v) => ({
			name: String(v.name),
			label: typeof v.label === 'string' && v.label ? v.label : String(v.name),
			description: typeof v.description === 'string' ? v.description : '',
			defaultValue: typeof v.defaultValue === 'string' ? v.defaultValue : ''
		}));
}

/** Names used as `{{ name }}` in `content`, in order of appearance. */
export function variablesInContent(content: string): string[] {
	const seen = new Set<string>();
	for (const m of content.matchAll(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g)) seen.add(m[1]!);
	return [...seen];
}

/** Replaces `{{ name }}` (any spacing) for every variable in `values`; other text is untouched. */
export function substituteVariables(content: string, values: Record<string, string>): string {
	let out = content;
	for (const [name, value] of Object.entries(values)) {
		if (!VAR_NAME.test(name)) continue;
		out = out.replace(new RegExp(`\\{\\{\\s*${escape(name)}\\s*\\}\\}`, 'g'), () => value);
	}
	return out;
}

/** Initial values for the deploy dialog: each variable's default. */
export function variableDefaults(vars: TemplateVariable[]): Record<string, string> {
	return Object.fromEntries(vars.map((v) => [v.name, v.defaultValue ?? '']));
}

/** Variables still without a value. */
export function missingVariables(vars: TemplateVariable[], values: Record<string, string>): string[] {
	return vars.filter((v) => !(values[v.name] ?? '').trim()).map((v) => v.label || v.name);
}

/** Problems with variable definitions (template editor). */
export function variableDefinitionProblems(vars: TemplateVariable[]): string[] {
	const problems: string[] = [];
	const seen = new Set<string>();
	vars.forEach((v, i) => {
		const name = v.name.trim();
		if (!name) problems.push(`Variable ${i + 1} has no name.`);
		else if (!VAR_NAME.test(name)) problems.push(`“${name}” is not a valid variable name (letters, digits and “_”).`);
		else if (seen.has(name)) problems.push(`“${name}” is defined twice.`);
		if (name && !v.label.trim()) problems.push(`Variable “${name}” needs a label.`);
		seen.add(name);
	});
	return problems;
}

// ---------------------------------------------------------------------------
// App template deploys

/** The value a template env entry starts with: its default, else the default choice. */
export function envDefault(e: NonNullable<AppTemplate['env']>[number]): string {
	if (e.default != null) return String(e.default);
	const choice = e.select?.find((s) => s.default) ?? e.select?.[0];
	return choice ? String(choice.value) : '';
}

/** Stack variables from a compose app template's `env`. */
export function templateEnvVars(t: Pick<AppTemplate, 'env'>): StackEnvVar[] {
	return (t.env ?? []).filter((e) => e?.name).map((e) => ({ name: e.name, value: envDefault(e) }));
}

/** Query string that pre-fills the container create page from a container app template. */
export function containerPrefillQuery(t: AppTemplate): string {
	const q = new URLSearchParams();
	if (t.image) q.set('image', t.registry && !t.image.startsWith(t.registry) ? `${t.registry.replace(/\/+$/, '')}/${t.image}` : t.image);
	if (t.name) q.set('name', t.name);
	for (const e of t.env ?? []) if (e?.name) q.append('env', `${e.name}=${envDefault(e)}`);
	for (const p of t.ports ?? []) if (p) q.append('port', p);
	for (const v of t.volumes ?? []) if (v?.container) q.append('volume', `${v.bind ? `${v.bind}:` : ''}${v.container}${v.readonly ? ':ro' : ''}`);
	for (const l of t.labels ?? []) if (l?.name) q.append('label', `${l.name}=${l.value ?? ''}`);
	if (t.restart_policy) q.set('restart', t.restart_policy);
	if (t.command) q.set('cmd', t.command);
	if (t.network) q.set('network', t.network);
	if (t.hostname) q.set('hostname', t.hostname);
	if (t.privileged) q.set('privileged', '1');
	if (t.interactive) q.set('tty', '1');
	return q.toString();
}

/** Plain text of a template note (often HTML): tags dropped, line breaks kept, common entities decoded. Never rendered as HTML. */
export function noteText(html: string | null | undefined): string {
	if (!html) return '';
	const entities: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', '#39': "'" };
	return html
		.replace(/<\s*(br|\/p|\/div|\/li)\s*\/?>/gi, '\n')
		.replace(/<[^>]*>/g, '')
		.replace(/&(amp|lt|gt|quot|apos|nbsp|#39);/g, (_, e: string) => entities[e] ?? '')
		.replace(/[ \t]+\n/g, '\n')
		.replace(/\n{3,}/g, '\n\n')
		.trim();
}

/** Only http(s) image URLs are shown. */
export const safeLogo = (url: string | null | undefined): string | null => (url && /^https?:\/\/\S+$/.test(url.trim()) ? url.trim() : null);
