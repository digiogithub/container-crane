import { auth } from '#lib/api/crane.ts';
import type { ApiError } from '#lib/api/client.ts';
import type { User } from '#lib/api/types.ts';
import type { SessionState } from './guard.ts';

/** The signed-in user. `state` drives the route guard in the root layout. */
class Session {
	state = $state<SessionState>('loading');
	user = $state<User | null>(null);
	/** Set when the session check failed for a reason other than 401 (server down). */
	error = $state<ApiError | null>(null);

	get isAdmin(): boolean {
		return this.user?.Role === 1;
	}

	/** Asks the server who we are. */
	async load(): Promise<void> {
		const r = await auth.me({ timeout: 10_000 });
		if (r.ok) {
			this.user = r.data;
			this.state = 'authenticated';
			this.error = null;
		} else if (r.error.kind === 'unauthorized') {
			this.expire();
		} else {
			// Keep the previous state; the layout shows the error and retries.
			this.error = r.error;
			if (this.state === 'loading') this.state = 'anonymous';
		}
	}

	async login(username: string, password: string): Promise<ApiError | null> {
		const r = await auth.login(username, password);
		if (!r.ok) return r.error;
		await this.load();
		return this.state === 'authenticated' ? null : this.error;
	}

	async logout(): Promise<void> {
		await auth.logout();
		this.expire();
	}

	/** Forgets the user (logout or a 401 from any request). */
	expire(): void {
		this.user = null;
		this.error = null;
		this.state = 'anonymous';
	}
}

export const session = new Session();
