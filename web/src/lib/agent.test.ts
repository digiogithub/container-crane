import { describe, expect, it } from "vitest";
import {
  agentRunSnippet,
  agentUrl,
  edgeAgentRunSnippet,
  randomSecret,
  shellQuote,
} from "./agent";

describe("agent helpers", () => {
  it("normalises agent addresses", () => {
    expect(agentUrl("10.0.0.5")).toBe("tcp://10.0.0.5:9001");
    expect(agentUrl(" host.lan:9002 ")).toBe("tcp://host.lan:9002");
    expect(agentUrl("tcp://h:9001")).toBe("tcp://h:9001");
    expect(agentUrl("https://h:9001/")).toBe("tcp://h:9001");
    expect(agentUrl("[::1]:9001")).toBe("tcp://[::1]:9001");
    expect(agentUrl("http://h:9001")).toBeNull();
    expect(agentUrl("unix:///var/run/docker.sock")).toBeNull();
    expect(agentUrl("h:99999")).toBeNull();
    expect(agentUrl("h/x")).toBeNull();
    expect(agentUrl("")).toBeNull();
  });

  it("renders the docker run snippet", () => {
    const s = agentRunSnippet();
    expect(s).toContain("-p 9001:9001");
    expect(s).toContain("-v /var/run/docker.sock:/var/run/docker.sock");
    expect(s).toContain("-v /var/lib/docker/volumes:/var/lib/docker/volumes");
    expect(s).not.toContain("AGENT_SECRET");
    expect(s.trim().split("\n").at(-1)).toMatch(/agent:/);
    expect(agentRunSnippet({ secret: "a b'c" })).toContain(
      `-e AGENT_SECRET='a b'\\''c' \\`,
    );
  });

  it("quotes and generates secrets", () => {
    expect(shellQuote("abc123")).toBe("abc123");
    expect(shellQuote("$x")).toBe(`'$x'`);
    expect(randomSecret(4, (a) => a.fill(255))).toBe("ffffffff");
    expect(randomSecret()).toMatch(/^[0-9a-f]{48}$/);
  });

  it("builds the edge agent command", () => {
    const s = edgeAgentRunSnippet({
      edgeId: "id-1",
      edgeKey: "a2V5",
      insecurePoll: true,
    });
    expect(s).toContain("-e EDGE=1 \\");
    expect(s).toContain("-e EDGE_ID=id-1 \\");
    expect(s).toContain("-e EDGE_KEY=a2V5 \\");
    expect(s).toContain("-e EDGE_INSECURE_POLL=1 \\");
    expect(s).not.toContain("-p ");
    expect(s.trim().endsWith("portainer/agent:2.27.9")).toBe(true);
    expect(s).not.toContain("EDGE_ASYNC");
    const a = edgeAgentRunSnippet({ edgeId: "id-1", edgeKey: "a2V5", asyncMode: true });
    expect(a).toContain("-e EDGE_ASYNC=1 \\");
  });
});
