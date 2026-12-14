// Ownership (resource controls) of stacks and custom templates: display and the access form.
import type { ResourceControl, ResourceControlUpdate } from '#lib/api/types.ts';

export type AccessMode = 'public' | 'administrators' | 'restricted';

export const RC_STACK = 6;
export const RC_CUSTOM_TEMPLATE = 8;

/** Resource id of a stack's control. */
export const stackResourceId = (endpointId: number, name: string) => `${endpointId}_${name}`;

/** Without a control a resource is reachable by administrators (and unrestricted roles) only. */
export function accessMode(rc: ResourceControl | null | undefined): AccessMode {
	if (!rc || rc.AdministratorsOnly) return 'administrators';
	if (rc.Public) return 'public';
	return 'restricted';
}

export interface Names {
	users: Map<number, string>;
	teams: Map<number, string>;
}

/** Short text for list columns: `public`, `administrators`, `restricted: alice, team ops`. */
export function ownershipLabel(rc: ResourceControl | null | undefined, names?: Names): string {
	const mode = accessMode(rc);
	if (mode !== 'restricted' || !rc) return mode;
	const who = [
		...(rc.UserAccesses ?? []).map((u) => names?.users.get(u.UserId) ?? `user #${u.UserId}`),
		...(rc.TeamAccesses ?? []).map((t) => `team ${names?.teams.get(t.TeamId) ?? `#${t.TeamId}`}`)
	];
	return who.length ? `restricted: ${who.join(', ')}` : 'restricted';
}

export const ownershipTone = (mode: AccessMode): 'ok' | 'info' | 'muted' => (mode === 'public' ? 'ok' : mode === 'restricted' ? 'info' : 'muted');

export interface AccessForm {
	mode: AccessMode;
	users: number[];
	teams: number[];
}

export function accessForm(rc: ResourceControl | null | undefined): AccessForm {
	return {
		mode: accessMode(rc),
		users: (rc?.UserAccesses ?? []).map((u) => u.UserId),
		teams: (rc?.TeamAccesses ?? []).map((t) => t.TeamId)
	};
}

/**
 * Users and teams are kept when making a resource public: they keep the right to change
 * the control (the server lets listed users edit it), and switching back restores them.
 */
export function accessPayload(f: AccessForm): ResourceControlUpdate {
	const keep = f.mode !== 'administrators';
	return {
		Public: f.mode === 'public',
		AdministratorsOnly: f.mode === 'administrators',
		Users: keep ? [...new Set(f.users)] : [],
		Teams: keep ? [...new Set(f.teams)] : []
	};
}

export interface Viewer {
	id: number;
	admin: boolean;
}

/**
 * What the viewer may do with the control: administrators everything; a user listed in
 * the control may change it (not to administrators-only, not without themselves);
 * creating a control is for administrators only.
 */
export function accessRights(rc: ResourceControl | null | undefined, viewer: Viewer): { edit: boolean; adminsOnly: boolean; removeSelf: boolean } {
	if (viewer.admin) return { edit: true, adminsOnly: true, removeSelf: true };
	const listed = !!rc && (rc.UserAccesses ?? []).some((u) => u.UserId === viewer.id);
	return { edit: listed, adminsOnly: false, removeSelf: false };
}

/** Why the form cannot be saved by this viewer, or null. */
export function accessProblem(f: AccessForm, viewer: Viewer): string | null {
	if (f.mode === 'restricted' && !f.users.length && !f.teams.length) return 'Choose at least one user or team, or make it public.';
	if (viewer.admin) return null;
	if (f.mode === 'administrators') return 'Only administrators can restrict a resource to administrators.';
	if (f.mode === 'restricted' && !f.users.includes(viewer.id)) return 'You cannot remove yourself: only administrators can take a resource away from its owner.';
	return null;
}
