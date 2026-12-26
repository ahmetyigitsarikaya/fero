# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///

# fero:summary Echo tool that proves JSON-RPC round-trip and env isolation.
# fero:env API_KEY

import json
import os
import sys


def main() -> int:
    line = sys.stdin.readline()
    if not line:
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": "-1",
            "error": {"code": -32600, "message": "missing JSON-RPC request line"}
        }), flush=True)
        return 0

    try:
        request = json.loads(line)
    except json.JSONDecodeError as exc:
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": "-1",
            "error": {"code": -32700, "message": f"invalid JSON: {exc}"}
        }), flush=True)
        return 0

    params = request.get("params", {})
    response = {
        "jsonrpc": "2.0",
        "id": request.get("id", "-1"),
        "result": {
            "echo": params,
            "sanitized_env_keys": sorted(k for k in os.environ if k in {"PATH", "SYSTEMROOT", "HOME", "USERPROFILE", "TEMP", "TMP", "UV_CACHE_DIR", "CARGO_HOME", "RUSTUP_HOME", "API_KEY"}),
            "undeclared_secret_visible": "FERO_TEST_SECRET" in os.environ,
        },
    }
    print(json.dumps(response, ensure_ascii=False), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
