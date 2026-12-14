/** Badge tone for a Docker container state (and health from its status text). */
export function stateTone(state: string, status = ''): 'ok' | 'warn' | 'danger' | 'muted' | 'info' {
	if (state === 'running') return /\(unhealthy\)/.test(status) ? 'danger' : /\(health: starting\)/.test(status) ? 'warn' : 'ok';
	if (state === 'paused' || state === 'restarting') return 'warn';
	if (state === 'dead') return 'danger';
	if (state === 'exited') return /Exited \(0\)/.test(status) ? 'muted' : 'danger';
	return 'info';
}
