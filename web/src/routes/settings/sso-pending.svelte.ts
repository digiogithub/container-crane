import { sso } from '#lib/api/crane.ts';

/** Number of SSO sign-in requests awaiting approval (admin only), shown on the settings tab. */
class SsoPendingCount {
	count = $state(0);

	async refresh(): Promise<void> {
		const r = await sso.pending({ quiet: true });
		if (r.ok) this.count = (r.data ?? []).length;
	}
}

export const ssoPending = new SsoPendingCount();
