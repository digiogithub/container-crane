// Route guard logic (pure, unit-tested): where to send the user for a session state.

export type SessionState = 'loading' | 'authenticated' | 'anonymous';

/** Pages reachable without a session. */
export const PUBLIC_PATHS = ['/login'];

export function isPublic(pathname: string): boolean {
	return PUBLIC_PATHS.some((p) => pathname === p || pathname.startsWith(p + '/'));
}

/** Only same-origin absolute paths are accepted as a post-login target. */
export function safeNext(next: string | null | undefined): string {
	if (!next || !next.startsWith('/') || next.startsWith('//') || next.startsWith('/\\')) return '/';
	if (isPublic(next.split(/[?#]/, 1)[0]!)) return '/';
	return next;
}

/** Login URL that returns to `url` afterwards. */
export function loginUrl(url: Pick<URL, 'pathname' | 'search'>): string {
	const here = url.pathname + url.search;
	return here === '/' || isPublic(url.pathname) ? '/login' : `/login?next=${encodeURIComponent(here)}`;
}

/** The redirect target for `url` in `state`, or `null` to stay. */
export interface UrlLike {
	pathname: string;
	search: string;
	searchParams: { get(name: string): string | null };
}

export function guardRedirect(state: SessionState, url: UrlLike): string | null {
	if (state === 'loading') return null;
	const pub = isPublic(url.pathname);
	if (state === 'anonymous' && !pub) return loginUrl(url);
	if (state === 'authenticated' && pub) return safeNext(url.searchParams.get('next'));
	return null;
}

/** Message for the `?error=` code the server appends after a failed SSO login. */
export function ssoErrorMessage(code: string | null): string | null {
	switch (code) {
		case null:
		case '':
			return null;
		case 'sso_denied':
			return 'Your account is not authorised to sign in here. Ask an administrator to add your email to the single sign-on allow-list.';
		case 'sso_pending':
			return 'Your sign-in request was sent to the administrators. You can sign in once they approve it.';
		case 'sso_failed':
			return 'Single sign-on failed. Try again, or sign in with a username and password.';
		default:
			return 'Sign-in failed. Try again.';
	}
}
