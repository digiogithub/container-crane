// Image build: option validation, `POST /build` query and stream message handling.
import { kvProblems, kvRecord, type KeyValue } from './key-values';

export interface BuildOptions {
	/** Image references to tag the result with (`name[:tag]`). */
	tags: string[];
	/** Dockerfile path inside the context (Engine default: `Dockerfile`). */
	dockerfile?: string;
	buildArgs: KeyValue[];
	labels: KeyValue[];
	target?: string;
	noCache: boolean;
	/** Always try to pull newer base images. */
	pull: boolean;
	/** e.g. `linux/amd64`. */
	platform?: string;
	/** Git repository or tarball URL the Engine fetches itself. */
	remote?: string;
}

export function emptyBuildOptions(): BuildOptions {
	return { tags: [''], dockerfile: '', buildArgs: [], labels: [], target: '', noCache: false, pull: false, platform: '', remote: '' };
}

// Reference grammar (distribution/reference): [domain/]path[:tag][@digest].
const DOMAIN_COMPONENT = '(?:[a-zA-Z0-9]|[a-zA-Z0-9][a-zA-Z0-9-]*[a-zA-Z0-9])';
const DOMAIN = `(?:${DOMAIN_COMPONENT}(?:\\.${DOMAIN_COMPONENT})*|\\[[0-9a-fA-F:]+\\])(?::[0-9]+)?`;
const PATH_COMPONENT = '[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*';
const TAG = '[\\w][\\w.-]{0,127}';
const DIGEST = '[A-Za-z][A-Za-z0-9]*(?:[-_+.][A-Za-z][A-Za-z0-9]*)*:[0-9a-fA-F]{32,}';
const REFERENCE = new RegExp(`^(?:(${DOMAIN})/)?(${PATH_COMPONENT}(?:/${PATH_COMPONENT})*)(?::(${TAG}))?(?:@(${DIGEST}))?$`);

/** Why `ref` is not a valid image reference, or null. Digests are refused unless allowed. */
export function imageRefProblem(ref: string, options: { allowDigest?: boolean } = {}): string | null {
	const r = ref.trim();
	if (!r) return 'Give an image name.';
	const m = REFERENCE.exec(r);
	if (!m) {
		if (/[A-Z]/.test(r.split(':')[0]!.split('/').slice(-1)[0]!)) return `“${r}”: repository names must be lowercase.`;
		return `“${r}” is not a valid image reference (name[:tag], e.g. registry.local:5000/team/app:1.0).`;
	}
	// A first component without `.`, `:` or `localhost` is part of the path, so it must be lowercase.
	const domain = m[1];
	if (domain && !/[.:]/.test(domain) && domain !== 'localhost' && domain !== domain.toLowerCase()) {
		return `“${r}”: repository names must be lowercase.`;
	}
	const name = domain ? `${domain}/${m[2]}` : m[2]!;
	if (name.length > 255) return `“${r}”: the repository name is longer than 255 characters.`;
	if (m[4] && !options.allowDigest) return `“${r}”: a digest cannot be used here, give a tag.`;
	return null;
}

const PLATFORM = /^[a-z0-9_]+\/[a-z0-9_]+(?:\/[a-z0-9_.]+)?$/;
const BUILD_ARG = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** Validation problems of the options (empty when the build can start). */
export function buildProblems(o: BuildOptions, source: 'editor' | 'upload' | 'url'): string[] {
	const problems: string[] = [];
	const tags = o.tags.map((t) => t.trim()).filter(Boolean);
	for (const t of tags) {
		const p = imageRefProblem(t);
		if (p) problems.push(p);
	}
	if (new Set(tags).size !== tags.length) problems.push('The same tag is listed twice.');
	problems.push(...kvProblems(o.buildArgs, 'Build argument', BUILD_ARG));
	problems.push(...kvProblems(o.labels, 'Label'));
	if (o.platform?.trim() && !PLATFORM.test(o.platform.trim())) problems.push('Platform must look like os/arch[/variant], e.g. linux/amd64.');
	if (o.target?.trim() && /\s/.test(o.target.trim())) problems.push('The target stage name cannot contain spaces.');
	const df = o.dockerfile?.trim() ?? '';
	if (df && (df.startsWith('/') || df.split('/').includes('..'))) problems.push('The Dockerfile path must be relative to the context.');
	if (source === 'url') {
		const remote = o.remote?.trim() ?? '';
		if (!remote) problems.push('Give the URL of a Git repository or a tar archive.');
		else if (!/^(https?:\/\/|git@|git:\/\/|github\.com\/)/.test(remote)) problems.push('The URL must start with http://, https://, git:// or git@.');
	}
	return problems;
}

/** Query string of `POST /build` (repeated `t`, JSON-encoded maps). */
export function buildQuery(o: BuildOptions, source: 'editor' | 'upload' | 'url'): string {
	const q = new URLSearchParams();
	for (const t of o.tags.map((t) => t.trim()).filter(Boolean)) q.append('t', t);
	const df = o.dockerfile?.trim();
	if (source === 'editor') q.set('dockerfile', 'Dockerfile');
	else if (df) q.set('dockerfile', df);
	if (source === 'url') q.set('remote', o.remote!.trim());
	const args = kvRecord(o.buildArgs);
	if (Object.keys(args).length) q.set('buildargs', JSON.stringify(args));
	const labels = kvRecord(o.labels);
	if (Object.keys(labels).length) q.set('labels', JSON.stringify(labels));
	if (o.target?.trim()) q.set('target', o.target.trim());
	if (o.noCache) q.set('nocache', '1');
	if (o.pull) q.set('pull', '1');
	if (o.platform?.trim()) q.set('platform', o.platform.trim());
	q.set('rm', '1');
	// Also remove the intermediate container of a failed step.
	q.set('forcerm', '1');
	return q.toString();
}

/** One JSON message of the build stream (classic builder). */
export interface BuildMessage {
	stream?: string;
	status?: string;
	id?: string;
	progress?: string;
	aux?: { ID?: string } | unknown;
	error?: string;
	errorDetail?: { message?: string; code?: number };
}

export type BuildEvent = { kind: 'log'; text: string } | { kind: 'progress'; id: string; text: string } | { kind: 'image'; id: string } | { kind: 'error'; text: string };

/** Classifies a stream message for the log view. */
export function buildEvent(m: BuildMessage): BuildEvent | null {
	if (m.error || m.errorDetail) return { kind: 'error', text: m.errorDetail?.message || m.error || 'Build failed' };
	const aux = m.aux as { ID?: unknown } | undefined;
	if (aux && typeof aux.ID === 'string') return { kind: 'image', id: aux.ID };
	if (typeof m.stream === 'string') return m.stream ? { kind: 'log', text: m.stream } : null;
	if (m.status) {
		const text = `${m.status}${m.progress ? ` ${m.progress}` : ''}`;
		return m.id ? { kind: 'progress', id: m.id, text } : { kind: 'log', text: `${text}\n` };
	}
	return null;
}

/** `Successfully built <id>` from classic builder output (when no aux message came). */
export function builtIdFromLog(text: string): string | null {
	const m = /Successfully built ([0-9a-f]{12,64})/.exec(text);
	return m ? m[1]! : null;
}

export const DOCKERFILE_TEMPLATE = `FROM alpine:latest
# COPY needs the files in the context: add them below the editor.
RUN echo "hello from container-crane" > /hello.txt
CMD ["cat", "/hello.txt"]
`;
