import { describe, expect, it } from "vitest";
import { buildRpcRequest, parseIncomingFrame } from "./rpcClient";

describe("rpcClient framing", () => {
  it("builds valid JSON-RPC 2.0 requests", () => {
    const req = buildRpcRequest("gui-1", "daemon.health", { verbose: true });
    expect(req).toEqual({
      jsonrpc: "2.0",
      id: "gui-1",
      method: "daemon.health",
      params: { verbose: true },
    });
  });

  it("distinguishes JSON-RPC responses from DaemonEvent envelopes", () => {
    const resp = parseIncomingFrame(
      JSON.stringify({ jsonrpc: "2.0", id: "gui-1", result: { status: "healthy" } }),
    );
    expect(resp?.kind).toBe("response");

    const ev = parseIncomingFrame(
      JSON.stringify({
        seq: 4,
        timestamp: "2026-12-24T20:00:00Z",
        session_id: "abc",
        event: { type: "token_delta", agent_id: "main", delta: "hi" },
      }),
    );
    expect(ev?.kind).toBe("event");
    if (ev?.kind === "event") {
      expect(ev.frame.event.type).toBe("token_delta");
    }

    expect(parseIncomingFrame("not-json")).toBeNull();
  });
});
