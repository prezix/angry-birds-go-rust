#!/usr/bin/env python3
"""NOT original. MCP (Model Context Protocol) server for the Angry Birds Go! Rust port.

Speaks MCP over stdio (JSON-RPC 2.0, one message per line) and forwards tool calls to the game's debug server
(`abg-game --debug-port N`, see game/src/debugserver.rs). No third-party dependencies.

Register it, e.g. in a project `.mcp.json`:
  {"mcpServers": {"abg": {"command": "py", "args": ["-3", "<repo>/tools/abg_mcp.py"]}}}
"""
import json
import os
import socket
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.environ.get("ABG_EXE", os.path.join(REPO, "game", "target", "fast", "abg-game.exe"))
PORT = int(os.environ.get("ABG_DEBUG_PORT", "47801"))
LOG = os.path.join(REPO, "game", "captures", "abg_mcp_game.log")

_proc = None
_sock = None
_buf = b""


def _connect(timeout=0.5):
    global _sock, _buf
    if _sock is not None:
        return _sock
    s = socket.create_connection(("127.0.0.1", PORT), timeout=timeout)
    s.settimeout(None)
    _sock, _buf = s, b""
    return s


def _send(line, timeout=30.0):
    """Sends one command line, returns the parsed JSON reply."""
    global _sock, _buf
    s = _connect()
    s.settimeout(timeout)
    try:
        s.sendall((line.strip() + "\n").encode())
        while b"\n" not in _buf:
            chunk = s.recv(65536)
            if not chunk:
                raise ConnectionError("game closed the connection")
            _buf += chunk
    except Exception:
        try:
            s.close()
        finally:
            _sock = None
        raise
    raw, _buf = _buf.split(b"\n", 1)
    return json.loads(raw.decode())


def _alive():
    try:
        return _send("ping", timeout=2.0).get("ok", False)
    except Exception:
        return False


def tool_launch(args):
    global _proc, _sock
    if _alive():
        return {"ok": True, "note": "game already running", "port": PORT}
    if not os.path.isfile(EXE):
        return {"ok": False, "error": f"{EXE} not built (cargo build --profile fast in game/)"}
    cmd = [EXE, "--debug-port", str(PORT)]
    if not args.get("vsync", False):
        cmd.append("--no-vsync")
    if args.get("landing", True):
        cmd.append("--landing")
    if args.get("gpu") in ("high", "low", "any"):
        cmd += ["--gpu", args["gpu"]]
    os.makedirs(os.path.dirname(LOG), exist_ok=True)
    log = open(LOG, "w", encoding="utf-8", errors="replace")
    _proc = subprocess.Popen(cmd, cwd=REPO, stdout=log, stderr=subprocess.STDOUT)
    _sock = None
    deadline = time.time() + float(args.get("timeout", 60))
    while time.time() < deadline:
        if _proc.poll() is not None:
            return {"ok": False, "error": f"game exited with code {_proc.returncode}", "log": LOG}
        if _alive():
            # the window exists once the first frame was drawn
            for _ in range(100):
                st = _send("state")
                if st.get("ok"):
                    return {"ok": True, "pid": _proc.pid, "port": PORT, "log": LOG, "state": st}
                time.sleep(0.1)
        time.sleep(0.25)
    return {"ok": False, "error": "timed out waiting for the debug server", "log": LOG}


def tool_command(args):
    return _send(args["command"], timeout=float(args.get("timeout", 30)))


def tool_bench(args):
    line = f"bench {args.get('scenario', 'all')} {int(args.get('event', 0))} {float(args.get('seconds', 10))}"
    return _send(line, timeout=float(args.get("timeout", 1800)))


def tool_quit(args):
    global _proc, _sock
    try:
        r = _send("quit", timeout=5)
    except Exception as e:
        r = {"ok": True, "note": f"not connected ({e})"}
    _sock = None
    if _proc is not None:
        try:
            _proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            _proc.kill()
        _proc = None
    return r


TOOLS = {
    "abg_launch": (
        "Start the Angry Birds Go! port with its debug server (or attach to a running one). vsync=false for benchmarks.",
        {"type": "object", "properties": {"vsync": {"type": "boolean"}, "landing": {"type": "boolean"}, "gpu": {"type": "string", "enum": ["default", "high", "low", "any"]}, "timeout": {"type": "number"}}},
        tool_launch,
    ),
    "abg_command": (
        "Send one debug-server command and return its JSON reply. Commands: ping, help, state, stats, reset_stats, "
        "goto <landing|map|settings>, event <n>, autopilot on|off, character <Name>|off, cam off|<x,y,z>, vsync on|off, "
        "key <name> down|up|tap, hold <name> <s>, click <x> <y> (1920x1080 stage), shot <file.png>, size <w> <h>.",
        {"type": "object", "properties": {"command": {"type": "string"}, "timeout": {"type": "number"}}, "required": ["command"]},
        tool_command,
    ),
    "abg_state": ("Current screen / race state, ability state and fps.", {"type": "object", "properties": {}}, lambda a: _send("state")),
    "abg_stats": ("Frame-time statistics since the last reset (avg fps, 1% low, p50/p95/p99, update and render CPU ms).",
                  {"type": "object", "properties": {}}, lambda a: _send("stats")),
    "abg_bench": (
        "Run an in-game benchmark scenario and return per-phase frame stats: menus, race, flycam (camera flying around "
        "the kart), abilities (every bird ability, tapped every 2 s), all (everything + races on events 4/11/19).",
        {"type": "object", "properties": {"scenario": {"type": "string", "enum": ["menus", "race", "flycam", "abilities", "all"]},
                                          "event": {"type": "integer"}, "seconds": {"type": "number"}, "timeout": {"type": "number"}}},
        tool_bench,
    ),
    "abg_quit": ("Close the game.", {"type": "object", "properties": {}}, tool_quit),
}


def _reply(id_, result=None, error=None):
    msg = {"jsonrpc": "2.0", "id": id_}
    if error is not None:
        msg["error"] = error
    else:
        msg["result"] = result
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def main():
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except json.JSONDecodeError:
            continue
        method, id_ = msg.get("method"), msg.get("id")
        if id_ is None:
            continue  # notifications (initialized, cancelled, ...)
        if method == "initialize":
            _reply(id_, {"protocolVersion": msg.get("params", {}).get("protocolVersion", "2024-11-05"),
                         "capabilities": {"tools": {}}, "serverInfo": {"name": "abg-port", "version": "0.1.0"}})
        elif method == "tools/list":
            _reply(id_, {"tools": [{"name": n, "description": d, "inputSchema": s} for n, (d, s, _) in TOOLS.items()]})
        elif method == "tools/call":
            name = msg["params"]["name"]
            args = msg["params"].get("arguments") or {}
            if name not in TOOLS:
                _reply(id_, error={"code": -32602, "message": f"unknown tool {name}"})
                continue
            try:
                out = TOOLS[name][2](args)
                _reply(id_, {"content": [{"type": "text", "text": json.dumps(out, indent=1)}], "isError": not out.get("ok", True)})
            except Exception as e:
                _reply(id_, {"content": [{"type": "text", "text": f"{type(e).__name__}: {e}"}], "isError": True})
        elif method == "ping":
            _reply(id_, {})
        else:
            _reply(id_, error={"code": -32601, "message": f"method not found: {method}"})


if __name__ == "__main__":
    main()
