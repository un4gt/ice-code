"""A durable, paginated Codex history shared across isolated app-server processes."""

import json
from pathlib import Path
import sqlite3
import sys

root = Path(__file__).parent
history = root / "history"
mode = (root / "mode").read_text()
loaded = False
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    params = request["params"]
    if method == "initialize":
        result = {"userAgent": "fixture/1.0"}
    elif method == "thread/read":
        result = {"thread": {"id": "native", "historyMode": "paginated",
                            "status": {"type": "idle" if loaded else "notLoaded"}}}
    elif method == "thread/resume":
        loaded = True
        result = {"thread": {"id": "native"}}
    elif method == "thread/turns/list":
        assert params["itemsView"] == "summary" and params["sortDirection"] == "desc"
        ids = history.read_text().split()[::-1]
        offset = int(params.get("cursor") or 0)
        result = {
            "data": [{"id": turn, "status": "completed"} for turn in ids[offset:offset + 1]],
            "nextCursor": str(offset + 1) if offset + 1 < len(ids) else None,
        }
    elif method == "thread/revert":
        assert loaded and params["threadId"] == "native"
        with sqlite3.connect(root / "workspace.sqlite3") as db:
            row = db.execute("SELECT payload FROM threads WHERE id = 't'").fetchone()
            assert json.loads(row[0])["metadata"]["native_rollback"]["nativeId"] == "native"
        with (root / "calls").open("a", encoding="utf-8", newline="\n") as calls:
            calls.write("revert\n")
        if mode == "rejected":
            print(json.dumps({"id": request["id"], "error": {"code": -1, "message": "rejected"}}), flush=True)
            continue
        ids = history.read_text().split()
        retained = ids[:ids.index(params["beforeTurnId"])]
        if mode == "conflict":
            retained.append("external")
        history.write_text(" ".join(retained))
        if mode == "lost":
            break
        result = {"thread": {"id": "native", "turns": []}}
    else:
        raise ValueError(method)
    print(json.dumps({"id": request["id"], "result": result}), flush=True)
