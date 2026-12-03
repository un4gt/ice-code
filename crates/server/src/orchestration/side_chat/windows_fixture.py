"""Run the Windows Side Chat integration test against a local Responses API fixture."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading


class ResponsesFixture(BaseHTTPRequestHandler):
    ids = itertools.count(1)

    def log_message(self, *_args):
        pass

    def reply(self, content, content_type):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)

    def do_GET(self):
        if self.headers.get("Upgrade", "").lower() == "websocket":
            self.send_error(404)
            return
        self.reply(b'{"data":[],"models":[]}', "application/json")

    def do_POST(self):
        if self.path.rstrip("/") != "/v1/responses":
            self.send_error(404)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        items = request["input"]
        tools = {tool.get("name") for tool in request["tools"]}
        outputs = {
            item.get("call_id"): item.get("output")
            for item in items
            if item.get("type") in ("function_call_output", "custom_tool_call_output")
        }
        latest_user = next(
            (str(item.get("content")) for item in reversed(items) if item.get("role") == "user"),
            "",
        )
        sequence = next(self.ids)
        item = self.next_item(tools, outputs, latest_user)
        item["id"] = f"fixture-item-{sequence}"
        response_id = f"fixture-response-{sequence}"
        events = [
            {"type": "response.created", "response": {"id": response_id}},
            {"type": "response.output_item.done", "item": item},
            {"type": "response.completed", "response": {"id": response_id, "usage": {
                "input_tokens": 12, "output_tokens": 8, "total_tokens": 20,
            }}},
        ]
        stream = "".join(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n" for event in events)
        self.reply(stream.encode(), "text/event-stream")

    @staticmethod
    def next_item(tools, outputs, latest_user):
        assert "read_workspace" in tools
        assert tools.isdisjoint({"exec_command", "write_stdin", "spawn_agent", "browser_use"})
        read_id = "side_fixture_read"
        patch_id = "side_fixture_patch"
        if "Continue the side chat fixture" in latest_user:
            message = "SIDE_CHAT_RESUMED" if read_id in outputs else "Missing prior tool result"
        elif read_id not in outputs:
            return {
                "type": "function_call", "call_id": read_id, "name": "read_workspace",
                "arguments": json.dumps({"path": "fixture.txt"}),
            }
        elif patch_id not in outputs and "apply_patch" in tools:
            return {
                "type": "custom_tool_call", "call_id": patch_id, "name": "apply_patch",
                "input": "*** Begin Patch\n*** Add File: side-chat-should-not-create.txt\n+fixture\n*** End Patch\n",
            }
        else:
            read_ok = "SIDE_CHAT_READ_OK" in str(outputs[read_id])
            patch_denied = patch_id not in outputs or "No usable execution environment" in str(outputs[patch_id])
            message = "SIDE_CHAT_READ_OK" if read_ok and patch_denied else "Side chat fixture failed"
        return {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": message}]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path)
    options = parser.parse_args()
    workspace = Path(__file__).resolve().parents[5]
    with tempfile.TemporaryDirectory(prefix="ice-side-chat-fixture-") as root:
        fixture = Path(root)
        with ThreadingHTTPServer(("127.0.0.1", 0), ResponsesFixture) as server:
            endpoint = f"http://127.0.0.1:{server.server_port}"
            (fixture / "auth.json").write_text(
                json.dumps({"auth_mode": "apikey", "OPENAI_API_KEY": "side-chat-fixture"}),
                encoding="utf-8",
            )
            (fixture / "config.toml").write_text(
                f'openai_base_url = "{endpoint}/v1"\nchatgpt_base_url = "{endpoint}/backend-api/"\n',
                encoding="utf-8",
            )
            environment = {
                name: value for name, value in os.environ.items()
                if not name.upper().startswith(("OPENAI_", "CODEX_", "ICE_CODEX_"))
            }
            environment.update(CODEX_HOME=str(fixture), NO_PROXY="127.0.0.1")
            command = ["rustup", "run", "stable", "cargo", "test", "--locked", "-p", "ice-code-server", "--lib"]
            if options.target_dir is not None:
                command.extend(["--target-dir", str(options.target_dir.resolve())])
            command.extend(["windows_side_chat_sends_and_resumes_the_isolated_thread", "--", "--ignored"])
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                return subprocess.run(command, cwd=workspace, env=environment, check=False).returncode
            finally:
                server.shutdown()
                worker.join()


if __name__ == "__main__":
    raise SystemExit(main())
