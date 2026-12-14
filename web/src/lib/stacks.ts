import type { Stack, StackEnvVar, StackStatus } from '#lib/api/types.ts';

export const STACK_STATUS: Record<StackStatus, { label: string; tone: 'ok' | 'muted' | 'warn' | 'danger' }> = {
	1: { label: 'active', tone: 'ok' },
	2: { label: 'inactive', tone: 'muted' },
	3: { label: 'deploying', tone: 'warn' },
	4: { label: 'error', tone: 'danger' }
};

export function stackStatus(s: Pick<Stack, 'Status'>): { label: string; tone: 'ok' | 'muted' | 'warn' | 'danger' | 'info' } {
	return STACK_STATUS[s.Status] ?? { label: `status ${s.Status}`, tone: 'info' };
}

export function stackKind(s: Pick<Stack, 'Type'>): 'compose' | 'kubernetes' | 'swarm' {
	return s.Type === 3 ? 'kubernetes' : s.Type === 1 ? 'swarm' : 'compose';
}

/** A deploy in progress: keep polling. */
export const isSettling = (s: Pick<Stack, 'Status'>) => s.Status === 3;

/**
 * Parses `.env` text (`KEY=value`, `export KEY=value`, comments, optional quotes) into
 * stack variables; later keys win. Returns the variables and the lines that were rejected.
 */
export function parseDotEnv(text: string): { vars: StackEnvVar[]; invalid: number[] } {
	const map = new Map<string, string>();
	const invalid: number[] = [];
	text.split(/\r?\n/).forEach((raw, i) => {
		const line = raw.trim();
		if (!line || line.startsWith('#')) return;
		const m = /^(?:export\s+)?([A-Za-z_][A-Za-z0-9_.-]*)\s*=\s*(.*)$/.exec(line);
		if (!m) return void invalid.push(i + 1);
		let value = m[2]!;
		if (value.length >= 2 && ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))) value = value.slice(1, -1);
		map.set(m[1]!, value);
	});
	return { vars: [...map].map(([name, value]) => ({ name, value })), invalid };
}

/** Problems with an env var list: empty or duplicate names, invalid characters. */
export function envProblems(vars: StackEnvVar[]): string[] {
	const problems: string[] = [];
	const seen = new Set<string>();
	vars.forEach((v, i) => {
		const name = v.name.trim();
		if (!name) problems.push(`Variable ${i + 1} has no name.`);
		else if (!/^[A-Za-z_][A-Za-z0-9_.-]*$/.test(name)) problems.push(`“${name}” is not a valid variable name.`);
		else if (seen.has(name)) problems.push(`“${name}” is defined twice.`);
		seen.add(name);
	});
	return problems;
}

/** Stack names: lowercase letters, digits, `-` and `_`, starting with a letter or digit (compose project rules). */
export function stackNameProblem(name: string): string | null {
	if (!name) return 'Give the stack a name.';
	if (!/^[a-z0-9][a-z0-9_-]*$/.test(name)) return 'Use lowercase letters, digits, “-” and “_”, starting with a letter or digit.';
	return null;
}

export const COMPOSE_TEMPLATE = `services:
  web:
    image: nginx:alpine
    ports:
      - "8080:80"
    restart: unless-stopped
`;

export const KUBE_TEMPLATE = `apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
spec:
  replicas: 1
  selector:
    matchLabels:
      app: web
  template:
    metadata:
      labels:
        app: web
    spec:
      containers:
        - name: web
          image: nginx:alpine
          ports:
            - containerPort: 80
`;
