// MCP endpoint (AI agents): URL and the client command shown to users.

export const mcpUrl = (origin: string) => `${origin.replace(/\/+$/, '')}/mcp`;

/** `claude mcp add …` for this server; `key` is a freshly created API key (never stored). */
export function mcpCommand(origin: string, key?: string | null): string {
	return `claude mcp add --transport http crane ${mcpUrl(origin)} --header "X-API-Key: ${key || '<your key>'}"`;
}
