"""Deterministic ACP v1 stdio agent. Uses only the Python standard library."""

import json
import os
import subprocess
import sys
import time
from urllib.parse import unquote, urlparse


SCENARIO, CWD, ARGUMENT = sys.argv[1:]
SESSION = "20261221-123456-abcdef" if SCENARIO == "freehand" else "acp/mock-session"
assert ARGUMENT == '空格 & quoted "argv"'
assert os.environ["ICE_ACP_MOCK"] == "explicit child environment"
assert os.path.samefile(CWD, os.getcwd())

model = "portable"
effort = "low"
authenticated = False
session_open = False


def send(**fields):
    print(json.dumps(dict(jsonrpc="2.0", **fields)), flush=True)


def read():
    line = sys.stdin.readline()
    if not line:
        return None
    frame = json.loads(line)
    assert frame["jsonrpc"] == "2.0"
    return frame


def reply(request, **result):
    send(id=request["id"], result=result)


def error(request, code):
    send(id=request["id"], error={"code": code, "message": "mock credential must stay private"})


def update(update_type, session=SESSION, **fields):
    send(method="session/update", params={
        "sessionId": session,
        "update": dict(sessionUpdate=update_type, **fields),
    })


def chunk(text, kind="agent_message_chunk", **fields):
    update(kind, content={"type": "text", "text": text}, **fields)


def configs():
    available = ["low", "medium"] if model == "portable" else ["high", "max"]
    return [
        {
            "id": "actual-model-key",
            "category": "model",
            "type": "select",
            "name": "Project models",
            "currentValue": model,
            "options": [
                {
                    "group": "local",
                    "name": "Local models",
                    "options": [
                        {"value": "portable", "name": "Portable for " + os.path.basename(CWD)},
                        {"value": "precise", "name": "Precise"},
                    ],
                }
            ],
        },
        {
            "id": "actual-effort-key",
            "category": "thought_level",
            "type": "select",
            "name": "Reasoning",
            "currentValue": effort,
            "options": [{"value": value, "name": value.title()} for value in available],
        },
    ]


TOOL = {
    "toolCallId": "tool-1",
    "kind": "execute",
    "title": "Run mock command",
    "rawInput": {"command": "echo mock"},
    "status": "in_progress",
    "locations": [{"path": os.path.join(CWD, "main.rs"), "line": 5}],
}
OPTIONS = [
    {"optionId": "persist-allow", "name": "Always allow", "kind": "allow_always"},
    {"optionId": "opaque-allow", "name": "Allow", "kind": "allow_once"},
    {"optionId": "opaque-reject", "name": "Reject", "kind": "reject_once"},
    {"optionId": "persist-reject", "name": "Always reject", "kind": "reject_always"},
]


def ask(request_id, session=SESSION, options=OPTIONS):
    send(id=request_id, method="session/request_permission",
         params={"sessionId": session, "toolCall": TOOL, "options": options})


def permission_reply(request_id, option=None):
    frame = read()
    outcome = {"outcome": "cancelled"} if option is None else {"outcome": "selected", "optionId": option}
    assert frame == {"jsonrpc": "2.0", "id": request_id, "result": {"outcome": outcome}}, frame


def prompt(request, params):
    assert session_open and params["sessionId"] == SESSION, params
    text = params["prompt"][0]["text"]
    if SCENARIO in ("guidance", "no-http"):
        expected = SCENARIO == "guidance" and text in ("first", "after compact")
        assert len(params["prompt"]) == (2 if expected else 1), params
        if expected:
            block = params["prompt"][1]
            assert block["annotations"]["audience"] == ["assistant"]
            assert "tool_call" in block["text"] and "private-token" not in block["text"]
        reply(request, stopReason="end_turn")
        return
    if SCENARIO == "daemon":
        update("tool_call", **TOOL)
        update("tool_call", toolCallId="watch", kind="execute", status="in_progress",
               rawInput={"IsDaemon": True})
        reply(request, stopReason="end_turn")
        update("tool_call_update", toolCallId="watch", status="cancelled")
        return
    if SCENARIO == "happy":
        assert text == "show protocol order" and model == "precise" and effort == "max"
        assert len(params["prompt"]) == 2
        link = params["prompt"][1]
        assert link["type"] == "resource_link" and link["name"] == "资料 #1.txt", link
        assert urlparse(link["uri"]).scheme == "file" and "%23" in link["uri"], link
        assert unquote(urlparse(link["uri"]).path).endswith("/资料 #1.txt"), link
        chunk("old text", session="different-session")
        chunk(text, "user_message_chunk")
        chunk("Thinking step", "agent_thought_chunk")
        chunk(" by step", "agent_thought_chunk")
        update("plan", entries=[{"content": "inspect", "status": "in_progress", "priority": "high"}])
        chunk("first", messageId="reply")
        ask("wrong-session", session="different-session")
        permission_reply("wrong-session")
        send(id=708, method="terminal/create", params={"sessionId": SESSION, "command": "ignored"})
        unsupported = read()
        assert unsupported["id"] == 708 and unsupported["error"]["code"] == -32601
        update("tool_call", **TOOL)
        ask("approval-a")
        permission_reply("approval-a", "opaque-allow")
        update("tool_call_update", toolCallId=TOOL["toolCallId"], status="completed")
        chunk(" second", messageId="reply")
    elif SCENARIO == "permissions":
        if text == "reject":
            ask(101)
            permission_reply(101, "opaque-reject")
        elif text == "ambiguous":
            ask(101, options=OPTIONS + [{"optionId": "other", "kind": "allow_once"}])
            permission_reply(101)
        elif text == "withdraw":
            ask(101)
            send(method="$/cancel_request", params={"requestId": 101})
            permission_reply(101)
        elif text == "complete":
            ask(101)
            reply(request, stopReason="end_turn")
            permission_reply(101)
            return
        else:
            raise AssertionError(text)
    elif SCENARIO == "cancel":
        ask(1)
        ask("second")
        cancel = read()
        assert cancel == {"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": SESSION}}
        permission_reply(1)
        permission_reply("second")
        ask("after-cancel")
        permission_reply("after-cancel")
        chunk("last update")
        reply(request, stopReason="cancelled")
        return
    elif SCENARIO in ("failure", "exit"):
        chunk("partial")
        sys.stderr.write("x" * (256 * 1024))
        sys.stderr.flush()
        if SCENARIO == "exit":
            sys.exit(7)
        print("bad stdout: mock credential must stay private", flush=True)
        return
    elif SCENARIO == "oversized":
        sys.stdout.write("x" * (4 * 1024 * 1024 + 1))
        sys.stdout.flush()
        return
    elif SCENARIO in ("resume", "resume-only"):
        update("usage_update", used=999, size=2000, session="different-session")
        update("usage_update", used=44, size=2000)
        assert model == "precise" and effort == "max", (model, effort)
        chunk("new turn")
    elif SCENARIO == "resume-no-options":
        with open("received-prompts", "a", encoding="utf-8", newline="\n") as received:
            received.write(json.dumps([model, text]) + "\n")
    elif SCENARIO == "auth-on-prompt":
        error(request, -32000)
        return
    elif SCENARIO in ("stalled", "child-holds-pipes"):
        descendant = subprocess.Popen(
            [sys.executable, "-I", "-S", "-c", "import time; time.sleep(45)"],
            stdin=subprocess.DEVNULL, stdout=sys.stdout, stderr=sys.stderr,
        )
        chunk(f"{os.getpid()} {descendant.pid}")
        if SCENARIO == "child-holds-pipes":
            ask("before-exit")
            permission_reply("before-exit", "opaque-reject")
            sys.exit(7)
        cancel = read()
        assert cancel["method"] == "session/cancel"
        for _ in range(200):
            time.sleep(0.05)
            chunk("still running")
        time.sleep(20)
        return
    if SCENARIO in ("resume", "resume-only"):
        reply(request, stopReason="end_turn", usage={
            "inputTokens": 71, "outputTokens": 9, "totalTokens": 80,
            "cachedReadTokens": 25, "cachedWriteTokens": 4, "thoughtTokens": 3,
        })
    else:
        reply(request, stopReason="end_turn")
    if SCENARIO == "no-load" and text == "First turn":
        update("usage_update", used=121, size=4096)
    if SCENARIO in ("resume", "resume-only"):
        update("usage_update", used=55)
        update("available_commands_update", availableCommands=[{"name": "compact"}])
    if SCENARIO == "happy":
        # Deliberate duplicate response exercises response ID correlation.
        reply(request, stopReason="end_turn")


first = read()
assert first["method"] == "initialize", first
assert first["params"]["protocolVersion"] == 1
assert first["params"]["clientCapabilities"] == {}
assert first["params"]["clientInfo"]["name"] == "ice_code"
capabilities = {"sessionCapabilities": {"close": {}}}
if SCENARIO == "guidance":
    capabilities["mcpCapabilities"] = {"http": True}
if SCENARIO == "resume":
    capabilities["sessionCapabilities"]["list"] = {}
if SCENARIO not in ("no-load", "resume-only", "resume-no-options"):
    capabilities["loadSession"] = True
if SCENARIO in ("resume-only", "resume-no-options"):
    capabilities["sessionCapabilities"]["resume"] = {}
auth_methods = [
    {"id": "mock-terminal", "name": "Terminal login", "type": "terminal"},
    {"id": "mock-login", "name": "Agent login"},
] if SCENARIO.startswith("auth") else []
reply(first, protocolVersion=2 if SCENARIO == "bad-version" else 1,
      agentInfo={"name": "freehand" if SCENARIO == "freehand" else "mock"},
      agentCapabilities=capabilities, authMethods=auth_methods)

while (message := read()) is not None:
    method = message["method"]
    params = message["params"]
    if method == "authenticate":
        assert SCENARIO == "auth" and params == {"methodId": "mock-login"} and not authenticated
        authenticated = True
        reply(message)
    elif method == "session/list":
        assert SCENARIO == "resume" and os.path.samefile(params["cwd"], CWD)
        reply(message, sessions=[{"sessionId": SESSION, "cwd": CWD},
                                 {"sessionId": "unrelated", "cwd": os.path.dirname(CWD)}])
    elif method in ("session/new", "session/load", "session/resume"):
        assert not session_open
        assert os.path.isabs(params["cwd"]) and os.path.samefile(params["cwd"], CWD), params
        if SCENARIO == "guidance":
            assert [s["name"] for s in params["mcpServers"]] == ["ice-code"]
        else:
            assert params["mcpServers"] == [], params
        if SCENARIO == "auth" and not authenticated:
            error(message, -32000)
            continue
        if method == "session/new":
            session_open = True
            if SCENARIO in ("resume", "resume-only"):
                update("usage_update", used=11, size=2000)
                update("usage_update", used=999, size=2000, session="different-session")
            if SCENARIO == "inventory":
                update("available_commands_update", availableCommands=[
                    {"name": "plan", "description": "Make a plan", "input": {"hint": "Topic"}},
                    {"name": "$guide", "description": "Workspace skill"},
                ])
            if SCENARIO == "no-load" or (
                SCENARIO == "freehand" and not os.environ.get("ICE_ACP_MOCK_ADVERTISE_MODEL")
            ):
                reply(message, sessionId=SESSION)
            else:
                reply(message, sessionId=SESSION, configOptions=configs())
        else:
            if params["sessionId"] != SESSION:
                error(message, -32002)
                continue
            session_open = True
            model, effort = "precise", "high"
            update("usage_update", used=22, size=2000)
            if method == "session/load":
                assert SCENARIO == "resume", method
                update("agent_message_chunk", session="unrelated", content={"type":"text","text":"unrelated"})
                chunk("old user input", "user_message_chunk")
                if "ICE_ACP_MOCK_GUIDANCE" in os.environ:
                    guidance = os.environ["ICE_ACP_MOCK_GUIDANCE"]
                    chunk(guidance[:15], "user_message_chunk")
                    chunk(guidance[15:], "user_message_chunk")
                chunk("old assistant output")
                update("tool_call", **TOOL)
                update("config_option_update", configOptions=configs())
                ask("replay-request")
                permission_reply("replay-request")
                reply(message)
            else:
                assert SCENARIO in ("resume-only", "resume-no-options"), method
                missing = SCENARIO == "resume-no-options" and not os.path.exists("models-ready")
                reply(message, configOptions=[] if missing else configs())
    elif method == "session/set_config_option":
        assert session_open and params["sessionId"] == SESSION
        if params["configId"] == "actual-model-key":
            assert params["value"] in ("portable", "precise")
            model = params["value"]
            effort = "low" if model == "portable" else "high"
        else:
            assert params["configId"] == "actual-effort-key"
            assert model == "precise" and params["value"] == "max"
            effort = params["value"]
        if SCENARIO in ("resume", "resume-only"):
            update("usage_update", used=33, size=2000)
        reply(message, configOptions=configs())
    elif method == "session/prompt":
        prompt(message, params)
    elif method == "session/close":
        assert session_open and params == {"sessionId": SESSION}
        session_open = False
        reply(message)
    else:
        raise AssertionError(method)
