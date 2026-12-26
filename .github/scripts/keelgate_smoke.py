"""Try a packaged `evo-keelgate` in a plain Alpine container.

    python3 keelgate_smoke.py <package.tar.gz> <version>

Checks the package's files, `--version` and `tools --json`, then runs one ACP
turn against a scripted model: the agent runs a program that calls `bash`, and
the model gets the command's output back. The config folder is read-only and the container has no
packages added (docs/features/keelgate-build/spec.md, FR-8).
"""

import json
import pathlib
import subprocess
import sys
import tarfile
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

IMAGE = "alpine:3.22"
TOOLS = [
    "agent", "bash", "edit", "message_agent", "read", "run_code", "skill", "update_todos", "write",
]  # fmt: skip
TURN_WITHIN = 90

requests = []


class Model(BaseHTTPRequestHandler):
    """Asks for one command, from a program, then says what it printed."""

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        requests.append(request)
        last = request["messages"][-1]
        if last["role"] == "tool":
            delta, finish = {"content": f"tool said: {last['content']}"}, "stop"
        else:
            code = "return (await $`cat /etc/alpine-release && echo from-the-shell`).trim();"
            call = {"index": 0, "id": "c1", "type": "function"}
            call["function"] = {"name": "run_code", "arguments": json.dumps({"code": code})}
            delta, finish = {"tool_calls": [call]}, "tool_calls"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for choice in ({"delta": delta}, {"delta": {}, "finish_reason": finish}):
            event = {"id": "x", "choices": [{"index": 0, **choice}]}
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_):
        pass


def unpack(package, folder):
    with tarfile.open(package) as tar:
        names = sorted(tar.getnames())
        assert names == ["LICENSE", "NOTICE", "evo-keelgate"], names
        tar.extractall(folder, filter="data")


def docker(folder, *command, interactive=False):
    mounts = []
    for name, mode in (("package", "ro"), ("config", "ro"), ("work", "rw"), ("sessions", "rw")):
        (folder / name).mkdir(exist_ok=True)
        mounts += ["-v", f"{folder / name}:/{name}:{mode}"]
    return [
        "docker", "run", "--rm", *(["-i"] if interactive else []), "--network", "host",
        "--read-only", "--tmpfs", "/tmp", *mounts, "-w", "/work",
        "-e", "EVO_CODING_AGENT_DIR=/config", "-e", "EVO_CODING_AGENT_SESSION_DIR=/sessions",
        "-e", "EVO_SHELL_PATH=/bin/sh",
        IMAGE, "/package/evo-keelgate", *command,
    ]  # fmt: skip


def turn(folder):
    command = docker(folder, "acp", "--model", "fake/m1", interactive=True)
    agent = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    limit = threading.Timer(TURN_WITHIN, agent.kill)
    limit.start()
    seen = []

    def ask(number, method, params):
        message = {"jsonrpc": "2.0", "id": number, "method": method, "params": params}
        agent.stdin.write(json.dumps(message) + "\n")
        agent.stdin.flush()
        for line in agent.stdout:
            answer = json.loads(line)
            seen.append(answer)
            if answer.get("id") == number and "method" not in answer:
                assert "result" in answer, answer
                return answer["result"]
        raise AssertionError(f"no answer to {method}: {seen}")

    try:
        ask(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        session = ask(2, "session/new", {"cwd": "/work", "mcpServers": []})["sessionId"]
        prompt = [{"type": "text", "text": "Which Alpine is this?"}]
        ended = ask(3, "session/prompt", {"sessionId": session, "prompt": prompt})
        assert ended["stopReason"] == "end_turn", ended
    finally:
        limit.cancel()
        agent.stdin.close()
        try:
            agent.wait(20)
        except subprocess.TimeoutExpired:
            agent.kill()
    # The program's result, and its command as a call of its own.
    assert "Script completed" in json.dumps(requests[-1]["messages"][-1]), requests[-1]
    ended = [m["params"]["update"] for m in seen if m.get("method") == "session/update"]
    ended = [u for u in ended if u.get("toolCallId", "").startswith("c1/")]
    assert ended and ended[-1]["status"] == "completed", seen
    assert "from-the-shell" in json.dumps(ended[-1]), ended
    assert len(requests) == 2, requests
    offered = sorted(tool["function"]["name"] for tool in requests[0]["tools"])
    assert offered == TOOLS, offered


def main(package, version):
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as name:
        folder = pathlib.Path(name)
        unpack(package, folder / "package")
        said = subprocess.check_output(docker(folder, "--version"), text=True).strip()
        assert said == f"evo-keelgate {version}", said
        tools = json.loads(subprocess.check_output(docker(folder, "tools", "--json")))
        assert sorted(tools["tools"]) == TOOLS, tools
        provider = {
            "baseUrl": f"http://127.0.0.1:{model.server_port}/v1",
            "api": "openai-completions",
            "apiKey": "placeholder",
            "models": [{"id": "m1"}],
        }
        models = json.dumps({"providers": {"fake": provider}})
        (folder / "config" / "models.json").write_text(models)
        turn(folder)
        # The container ran as root: give the files back before they are removed.
        subprocess.run(
            ["docker", "run", "--rm", "-v", f"{folder}:/all", IMAGE, "chmod", "-R", "a+rwX", "/all"],
            check=False,
        )
    print(f"{said}: version, tools and a turn are fine in {IMAGE}")
    system = [m["content"] for m in requests[0]["messages"] if m["role"] in ("system", "developer")]
    sizes = len(json.dumps(system)), len(json.dumps(requests[0]["tools"]))
    print("system prompt: {} bytes, tools: {} bytes".format(*sizes))


if __name__ == "__main__":
    main(*sys.argv[1:])
