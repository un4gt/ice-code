"""Supply missing ACP reasoning controls inside the FreeHand CLI child only."""

import os
import sys

sys.argv = sys.argv[1:]
try:
    from freehand import acp, session
    from freehand.cli import main
except ImportError:
    # The launcher may rely on packages outside the isolated interpreter.
    os.execv(sys.argv[0], sys.argv)

if not (hasattr(getattr(acp, "Server", None), "dispatch")
        and callable(getattr(session, "model_efforts", None))):
    os.execv(sys.argv[0], sys.argv)

EFFORT = "ice/reasoning_effort"


def effort_option(cfg):
    levels = session.model_efforts(cfg)
    current = cfg.get("reasoning_effort")
    if not levels or current not in levels:
        return None
    return {
        "id": EFFORT,
        "category": "thought_level",
        "type": "select",
        "name": "Reasoning effort",
        "currentValue": current,
        "options": [{"value": level, "name": level} for level in levels],
    }


class IceServer(acp.Server):
    def dispatch(self, method, params, rid):
        if method == "session/set_config_option" and params.get("configId") == EFFORT:
            sid = acp.string(params, "sessionId")
            conversation = self.sessions.get(sid)
            if conversation is None or not getattr(conversation, "_ice_effort", False):
                raise acp.RpcError(-32602, "No reasoning selector for this session.")
            with conversation.lock:
                if conversation.active:
                    raise acp.RpcError(-32000, "Cannot change effort during a turn.")
                cfg = conversation.ctl.agent.cfg
                value = acp.string(params, "value")
                option = effort_option(cfg)
                if not option or not any(item["value"] == value for item in option["options"]):
                    raise acp.RpcError(-32602, "Unsupported reasoning effort.")
                # Controller.configure also saves the global connection default.
                # Ice owns turn settings and reapplies them after session/load.
                cfg["reasoning_effort"] = value
                option["currentValue"] = value
                return {"configOptions": [option]}

        result = super().dispatch(method, params, rid)
        if method in ("session/new", "session/load") and "configOptions" not in result:
            sid = result.get("sessionId") or params.get("sessionId")
            conversation = self.sessions.get(sid)
            if conversation is not None:
                option = effort_option(conversation.ctl.agent.cfg)
                if option:
                    conversation._ice_effort = True
                    result["configOptions"] = [option]
        return result


# The CLI constructs acp.Server in acp.run. Keep its argument parsing, bounded
# stdio transport, cancellation and teardown, including on session reload.
acp.Server = IceServer
sys.exit(main())
