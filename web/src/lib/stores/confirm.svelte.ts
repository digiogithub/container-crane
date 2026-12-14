export interface ConfirmRequest {
	title: string;
	message: string;
	confirmLabel?: string;
	danger?: boolean;
	/** Optional checkbox (e.g. "also remove volumes"); its value is returned. */
	option?: string;
}

interface Pending extends ConfirmRequest {
	resolve: (result: { confirmed: boolean; option: boolean }) => void;
}

/** Promise-based confirmation dialog rendered by `ConfirmDialog.svelte`. */
class Confirmer {
	pending = $state<Pending | null>(null);

	ask(request: ConfirmRequest): Promise<{ confirmed: boolean; option: boolean }> {
		this.pending?.resolve({ confirmed: false, option: false });
		return new Promise((resolve) => {
			this.pending = { ...request, resolve };
		});
	}

	async confirm(request: ConfirmRequest): Promise<boolean> {
		return (await this.ask(request)).confirmed;
	}

	settle(confirmed: boolean, option = false): void {
		const p = this.pending;
		this.pending = null;
		p?.resolve({ confirmed, option });
	}
}

export const confirmer = new Confirmer();
