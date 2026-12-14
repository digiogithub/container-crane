import type { SsoDomainRule, SsoProvider } from '#lib/api/types.ts';

export type RuleKind = 'domain' | 'org';

/** Rule as edited in the form. */
export interface RuleDraft {
	provider: SsoProvider;
	kind: RuleKind;
	value: string;
	/** `null` for no team. */
	teamId: number | null;
	enabled: boolean;
}

/** Display name of a provider; `names` holds configured names (the generic OIDC provider has one). */
export function providerLabel(p: string | null | undefined, names: Record<string, string> = {}): string {
	if (p == null) return 'any';
	if (names[p]) return names[p];
	return p === 'github' ? 'GitHub' : p === 'google' ? 'Google' : p === 'oidc' ? 'OpenID Connect' : p;
}

/** Configured display names by provider id, from `GET /api/crane/auth/providers`. */
export const providerNames = (list: { id: string; name?: string | null }[]): Record<string, string> =>
	Object.fromEntries(list.filter((p) => p.name).map((p) => [p.id, p.name as string]));

/** Trims, drops a leading `@` and lowercases, as the server does. */
export const cleanTarget = (s: string): string => s.trim().replace(/^@+/, '').toLowerCase();

const validLabel = (s: string) => s.length > 0 && s.length <= 253 && /^[a-z0-9.-]+$/i.test(s);

/** Validation mirroring the server: `null` when the draft is acceptable, otherwise the message to show. */
export function validateRule(d: RuleDraft): string | null {
	const v = cleanTarget(d.value);
	if (d.kind === 'org') {
		if (d.provider !== 'github') return 'Organisation rules are for GitHub only.';
		if (!v) return 'Give the GitHub organisation.';
		if (!validLabel(v)) return 'An organisation name has only letters, digits, dots and hyphens.';
		return null;
	}
	if (!v) return 'Give the email domain, e.g. example.com.';
	if (!validLabel(v) || !v.includes('.')) return 'Give a domain such as example.com (letters, digits, dots and hyphens).';
	return null;
}

/** Request body for the rule API (exactly one of domain/org). */
export function ruleBody(d: RuleDraft): Omit<SsoDomainRule, 'id'> {
	const v = cleanTarget(d.value);
	return {
		provider: d.provider,
		domain: d.kind === 'domain' ? v : null,
		org: d.kind === 'org' ? v : null,
		team_id: d.teamId,
		enabled: d.enabled
	};
}

export const emptyDraft = (): RuleDraft => ({ provider: 'google', kind: 'domain', value: '', teamId: null, enabled: false });

export function draftOf(r: SsoDomainRule): RuleDraft {
	const org = r.org ?? '';
	return { provider: r.provider, kind: org ? 'org' : 'domain', value: org || (r.domain ?? ''), teamId: r.team_id ?? null, enabled: r.enabled };
}

/** Human description of what a rule matches, e.g. `Google, emails @corp.com`. */
export function ruleLabel(r: Pick<SsoDomainRule, 'provider' | 'domain' | 'org'>, names: Record<string, string> = {}): string {
	if (r.org) return `${providerLabel(r.provider, names)}, members of the ${r.org} organisation`;
	return `${providerLabel(r.provider, names)}, verified emails @${r.domain ?? '?'}`;
}

/** Label of the rule a request matched (the rule may have been deleted since). */
export function pendingRuleLabel(rules: SsoDomainRule[], ruleId: number, names: Record<string, string> = {}): string {
	const r = rules.find((x) => x.id === ruleId);
	return r ? ruleLabel(r, names) : `rule #${ruleId}`;
}

/** Badge text of the SSO tab: '' when nothing is pending. */
export const pendingBadge = (n: number): string => (n <= 0 ? '' : n > 99 ? '99+' : String(n));
