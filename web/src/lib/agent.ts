// Pure helpers for environments reached through the standard agent (port 9001).

export const AGENT_PORT = 9001;
/** Image of the standard agent this server is compatible with (see ADR 0010). */
export const AGENT_IMAGE = "portainer/agent:lts";

/**
 * Normalises what the user typed (`host`, `host:9001`, `tcp://host:9001`,
 * `https://host:9001`) to the `tcp://host:port` URL the server stores; null when invalid.
 */
export function agentUrl(input: string): string | null {
  let rest = input.trim().replace(/\/+$/, "");
  const scheme = /^([a-z]+):\/\//i.exec(rest);
  if (scheme) {
    if (!["tcp", "https"].includes(scheme[1]!.toLowerCase())) return null;
    rest = rest.slice(scheme[0].length);
  }
  if (!rest || /[\s/]/.test(rest)) return null;
  // [v6]:port, host:port or host.
  const m = /^(\[[0-9a-f:.]+\]|[^:[\]]+)(?::(\d{1,5}))?$/i.exec(rest);
  if (!m) return null;
  const port = m[2] ? Number(m[2]) : AGENT_PORT;
  if (port < 1 || port > 65535) return null;
  return `tcp://${m[1]}:${port}`;
}

/** `docker run` command that starts the agent on a Docker host. */
export function agentRunSnippet(
  options: { secret?: string; image?: string; port?: number } = {},
): string {
  const port = options.port ?? AGENT_PORT;
  const lines = [
    "docker run -d \\",
    "  --name crane_agent \\",
    "  --restart=always \\",
    `  -p ${port}:9001 \\`,
    "  -v /var/run/docker.sock:/var/run/docker.sock \\",
    "  -v /var/lib/docker/volumes:/var/lib/docker/volumes \\",
  ];
  if (options.secret)
    lines.push(`  -e AGENT_SECRET=${shellQuote(options.secret)} \\`);
  lines.push(`  ${options.image ?? AGENT_IMAGE}`);
  return lines.join("\n");
}

/** Single-quotes a value for a POSIX shell when it needs it. */
export function shellQuote(value: string): string {
  return /^[A-Za-z0-9_@%+=:,./-]+$/.test(value)
    ? value
    : `'${value.replaceAll("'", `'\\''`)}'`;
}

/** Random shared secret for `AGENT_SECRET` (hex). */
export function randomSecret(
  bytes = 24,
  fill: (a: Uint8Array<ArrayBuffer>) => Uint8Array = (a) =>
    crypto.getRandomValues(a),
): string {
  return [...fill(new Uint8Array(bytes))]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

/** Edge agent image the edge protocol was verified against (ADR 0010). */
export const EDGE_AGENT_IMAGE = "portainer/agent:2.27.9";

/**
 * `docker run` command that starts an edge agent: it polls this server and opens its
 * tunnel on demand, so the Docker host needs no inbound port.
 */
export function edgeAgentRunSnippet(options: {
  edgeId: string;
  edgeKey: string;
  secret?: string;
  image?: string;
  insecurePoll?: boolean;
  /** Async mode: the agent pushes snapshots and fetches commands, no tunnel. */
  asyncMode?: boolean;
}): string {
  const lines = [
    "docker run -d \\",
    "  --name crane_edge_agent \\",
    "  --restart=always \\",
    "  -v /var/run/docker.sock:/var/run/docker.sock \\",
    "  -v /var/lib/docker/volumes:/var/lib/docker/volumes \\",
    "  -v crane_edge_agent_data:/data \\",
    "  -e EDGE=1 \\",
    `  -e EDGE_ID=${shellQuote(options.edgeId)} \\`,
    `  -e EDGE_KEY=${shellQuote(options.edgeKey)} \\`,
  ];
  if (options.insecurePoll) lines.push("  -e EDGE_INSECURE_POLL=1 \\");
  if (options.asyncMode) lines.push("  -e EDGE_ASYNC=1 \\");
  if (options.secret)
    lines.push(`  -e AGENT_SECRET=${shellQuote(options.secret)} \\`);
  lines.push(`  ${options.image ?? EDGE_AGENT_IMAGE}`);
  return lines.join("\n");
}
