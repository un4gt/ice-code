"""Synthetic agy used only by the Antigravity driver integration tests."""
import json
import os
import pathlib
import sqlite3
import sys
import urllib.request

args = sys.argv[1:]
if args == ["--version"]:
    print("1.5.24")
    sys.exit(0)

if args == ["models"]:
    token = pathlib.Path(os.environ["GEMINI_HOME"]) / "antigravity-cli" / "antigravity-oauth-token"
    if not token.exists():
        print("Please sign in to list models", file=sys.stderr)
        sys.exit(1)
    sys.exit(0)

if args == ["usage", "--json"]:
    root = pathlib.Path(os.environ["GEMINI_HOME"]) if "GEMINI_HOME" in os.environ else pathlib.Path.home() / ".gemini"
    token = root / "antigravity-cli" / "antigravity-oauth-token"
    assert token.read_text() == "fixture-account"
    assert "GEMINI_API_KEY" not in os.environ and "GOOGLE_GEMINI_BASE_URL" not in os.environ
    print(json.dumps({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.279064,"reset_time":"2026-12-09T07:26:03Z"},
                                            {"id":"gemini-5h","window":"5h","remaining_fraction":0.771618,"reset_time":"2026-12-04T11:40:39Z"}]},
        {"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
                                                  {"id":"3p-5h","window":"5h","remaining_fraction":1}]}]}}}))
    sys.exit(0)

assert args[:2] == ["acp", "--gemini-dir"]
profile = pathlib.Path(args[2])
assert args[3] == "--app-data-dir" and args[4] in ("antigravity-cli", "antigravity-acp")
directory = profile / args[4]
environment_login = args[4] == "antigravity-cli"
method = "oauth-personal" if environment_login else json.loads((directory / "settings.json").read_text())["auth"]["type"]
token = directory / "antigravity-oauth-token"
if method == "oauth-personal":
    if not environment_login:
        assert os.environ["AGY_ACP_FORCE_FILE_STORAGE"] == "1" and os.environ.get("SSH_CONNECTION")
    assert "GEMINI_API_KEY" not in os.environ and "GOOGLE_GEMINI_BASE_URL" not in os.environ
else:
    assert os.environ.get("GEMINI_API_KEY") == "fixture-key"

if args[-1] == "--login":
    print("https://accounts.google.com/o/oauth2/auth?state=test&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback", flush=True)
    assert input() == "fixture-code"
    token.write_text("fixture-account")
    sys.exit(0)

session_id = "fixture-native"
authenticated = False
capability_file = directory / "fixture-capabilities.json"
capability_meta = json.loads(capability_file.read_text()) if capability_file.exists() else {}

def options(model):
    levels = ["low", "high"] if model == "fixture-model" else ["medium"]
    return [
        {"id":"model","type":"select","currentValue":model,"options":[
            {"value":"fixture-model","name":"Fixture model"},{"value":"alternate","name":"Alternate"}]},
        {"id":"thinking","category":"thought_level","type":"select","currentValue":levels[0],
         "options":[{"value":level,"name":level} for level in levels]},
    ]

def emit(frame):
    print(json.dumps({"jsonrpc": "2.0", **frame}), flush=True)

def update(event, **fields):
    emit({"method":"session/update","params":{"sessionId":session_id,"update":{"sessionUpdate":event, **fields}}})

for line in sys.stdin:
    message = json.loads(line)
    call = message["method"]
    params = message["params"]
    result = {}
    if call == "initialize":
        result = {"protocolVersion":1,"agentCapabilities":{"loadSession":True,"auth":{"logout":{}},"sessionCapabilities":{"resume":{}}}}
        if capability_meta:
            result["agentCapabilities"]["_meta"] = capability_meta
            result["agentCapabilities"]["mcpCapabilities"] = {"http": True}
    elif call == "authenticate":
        assert not environment_login, "environment login must not start an authentication flow"
        assert params["methodId"] == method
        authenticated = method == "gemini-api-key" or token.exists()
        if not authenticated:
            emit({"id":message["id"],"error":{"code":-32603,"message":"No browser is available here (no graphical display is available to open a browser). Run `agy acp --login` in a terminal on this machine, then retry; or use a Gemini API key."}})
            continue
    elif call in ("session/new","session/resume"):
        if capability_meta.get("antigravity", {}).get("systemPrompt", {}).get("append") is True:
            guidance = params["_meta"]["antigravity"]["systemPrompt"]["append"]
            assert "ask_question" in guidance
            if params["mcpServers"]:
                assert guidance.count("tool_call") == 1
            assert params["_meta"] == {"antigravity": {"systemPrompt": {"append": guidance}}}
        else:
            assert "_meta" not in params
        if environment_login and not token.exists():
            emit({"id":message["id"],"error":{"code":-32000,"message":"Authentication required"}})
            continue
        assert authenticated or environment_login
        if call == "session/resume":
            assert params["sessionId"] == session_id
        current_options = options("fixture-model")
        result = {"sessionId":session_id,"configOptions":current_options}
    elif call == "session/set_config_option":
        option = next(item for item in current_options if item["id"] == params["configId"])
        assert any(choice["value"] == params["value"] for choice in option["options"])
        if option["id"] == "model":
            current_options = options(params["value"])
        else:
            option["currentValue"] = params["value"]
        result = {"configOptions":current_options}
    elif call == "session/prompt":
        assert "_meta" not in params
        assert "ask_question" not in json.dumps(params["prompt"])
        if capability_meta:
            prompt = params["prompt"]
            if capability_meta["antigravity"]["systemPrompt"]["append"]:
                assert len(prompt) == 1
            else:
                assert len(prompt) == 2 and "tool_call" in prompt[-1]["text"]
                prompt.pop()
        text = params["prompt"][-1]["text"]
        if text == "ordinary":
            update("agent_message_chunk", content={"type":"text","text":"done"})
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            continue
        if text == "start daemons":
            for worker in ("server", "watcher"):
                update("tool_call", toolCallId=worker, kind="execute", status="in_progress",
                       rawInput={"CommandLine":worker,"IsDaemon":True})
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            continue
        if text == "stop watcher":
            update("tool_call_update", toolCallId="watcher", status="completed")
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            continue
        if text == "finish after reply":
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            update("tool_call_update", toolCallId="server", status="failed")
            continue
        if text == "disconnect":
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            sys.exit(0)
        if text == "wake for permission":
            update("tool_call", toolCallId="worker", kind="execute", status="in_progress",
                   rawInput={"CommandLine":"echo worker","IsDaemon":True})
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            emit({"id":"wake-approval","method":"session/request_permission","params":{
                "sessionId":session_id,"toolCall":{"toolCallId":"inspect","kind":"execute",
                    "rawInput":{"CommandLine":"echo ready","WorkingDirectory":"fixture-dir"}},
                "options":[{"optionId":"once","kind":"allow_once"}]}})
            answer = json.loads(input())
            assert answer["id"] == "wake-approval" and answer["result"]["outcome"]["optionId"] == "once"
            for _ in range(2):
                update("tool_call_update", toolCallId="worker", status="completed",
                       rawOutput={"combined_output":"worker finished","exit_code":0})
            update("agent_message_chunk",content={"type":"text","text":"continued"})
            update("usage_update")
            continue
        if text == "schedule":
            update("tool_call",toolCallId="alarm",title="Run schedule",status="in_progress")
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            update("tool_call_update",toolCallId="alarm",status="completed")
            update("agent_message_chunk",content={"type":"text","text":"scheduled reply"})
            update("usage_update")
            continue
        if text == "ask and wait":
            original = message["id"]
            emit({"id":"form","method":"elicitation/create","params":{
                "sessionId":session_id,"mode":"form","message":"Pick tests",
                "requestedSchema":{"type":"object","properties":{
                    "q1":{"type":"array","title":"Tests","items":{"type":"string","enum":["a","b"]}},
                    "q1_other":{"type":"string","title":"Other"}
                }}
            }})
            answer = json.loads(input())
            assert answer["id"] == "form" and answer["result"]["content"] == {"q1":["a","b"],"q1_other":"custom"}
            update("tool_call",toolCallId="daemon",kind="execute",status="in_progress",rawInput={"IsDaemon":True})
            continue
        if text == "steer":
            emit({"id":original,"result":{"stopReason":"end_turn"}})
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            update("agent_message_chunk",messageId="wake",content={"type":"text","text":"awake"})
            continue
        if text == "next":
            for _ in range(2):
                update("tool_call_update",toolCallId="daemon",status="completed")
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            continue
        if text == "switch-and-compact":
            assert next(item for item in current_options if item["id"] == "thinking")["currentValue"] == "high"
            update("usage_update", used=77, size=1000)
            update("config_option_update", configOptions=options("alternate"))
            update("usage_update", used=88, size=2000)
            update("compaction_update", compactionId="cmp-agy", status="in_progress")
            update("compaction_update", compactionId="cmp-agy", status="completed", summary="Kept active edits")
            emit({"id":message["id"],"result":{"stopReason":"end_turn"}})
            continue
        endpoint = os.environ["GOOGLE_GEMINI_BASE_URL"]
        assert endpoint.startswith("http://127.0.0.1:")
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(urllib.request.Request(endpoint+"/generate",data=b"fixture"),timeout=3) as response:
            assert response.status == 200
        conversations = directory / "conversations"
        conversations.mkdir(exist_ok=True)
        with sqlite3.connect(conversations / (session_id+".db")) as db:
            db.execute("create table if not exists steps(idx integer primary key, step_type integer, step_payload blob)")
            kind = 17 if params["prompt"][-1]["text"] == "reject" else 15
            db.execute("insert into steps(step_type,step_payload) values(?,?)",(kind,b"RESOURCE_EXHAUSTED"))
        result = {"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4,"totalTokens":14}}
    elif call == "logout":
        token.unlink(missing_ok=True)
    else:
        raise AssertionError(call)
    print(json.dumps({"jsonrpc":"2.0","id":message["id"],"result":result}),flush=True)
