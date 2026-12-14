import { describe, expect, it } from 'vitest';
import { mcpCommand, mcpUrl } from './mcp';

describe('mcp helpers', () => {
	it('builds the URL and the client command', () => {
		expect(mcpUrl('https://crane.example.com/')).toBe('https://crane.example.com/mcp');
		expect(mcpCommand('https://crane.example.com')).toBe('claude mcp add --transport http crane https://crane.example.com/mcp --header "X-API-Key: <your key>"');
		expect(mcpCommand('http://127.0.0.1:9000', 'ptr_abc')).toContain('"X-API-Key: ptr_abc"');
	});
});
