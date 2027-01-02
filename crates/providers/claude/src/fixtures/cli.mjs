// Synthetic CLI frames for the public Agent SDK 0.3.321 query API.
import { randomUUID } from "node:crypto";
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
function option(name) {
  const assignment = args.find((argument) => argument.startsWith(name + "="));
  return assignment ? assignment.slice(name.length + 1)
    : args.includes(name) ? args[args.indexOf(name) + 1] : undefined;
}
if (args[0] === "--version") {
  console.log("2.1.321 (Claude Code fixture)");
} else if (args[0] === "auth") {
  const loggedIn = !existsSync("unauthenticated");
  console.log(JSON.stringify({ loggedIn }));
  process.exitCode = loggedIn ? 0 : 1;
} else {
  const resume = option("--resume");
  const session_id = resume ?? option("--session-id");
  const transcript = `session-${session_id}`;
  const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
  const message = (frame) => send({ uuid: randomUUID(), session_id, ...frame });
  const answer = (id, response = {}) => send({
    type: "control_response", response: { subtype: "success", request_id: id, response },
  });
  const request = (request_id, tool_name, input) => send({
    type: "control_request", request_id,
    request: { subtype: "can_use_tool", tool_name, input, tool_use_id: `tool-${request_id}` },
  });
  const result = (text, is_error = false, fields = {}) => message({
    type: "result", subtype: "success", is_error, result: text, duration_ms: 0, duration_api_ms: 0,
    num_turns: 1, total_cost_usd: 0, usage: { input_tokens: 3, output_tokens: 1 },
    modelUsage: {}, permission_denials: [], ...fields,
  });
  const decisions = {};
  let preToolHooks;
  let interrupted = false;
  let initialPrompt;
  let waitingSteer;

  for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
    const frame = JSON.parse(line);
    if (frame.type === "control_request") {
      if (frame.request.subtype === "initialize") {
        preToolHooks = frame.request.hooks?.PreToolUse;
        writeFileSync("fixture-initialize.json", JSON.stringify(args));
        writeFileSync("fixture-append.json", JSON.stringify(frame.request.appendSystemPrompt ?? null));
        answer(frame.request_id, {
          commands: [{ name: "review", description: "Review changes", argumentHint: "" }], output_style: "default", available_output_styles: ["default"],
          models: [{ value: "sonnet", displayName: "Sonnet", supportsEffort: true, supportedEffortLevels: ["high", "xhigh"] }],
          account: { apiProvider: "firstParty" },
        });
      } else if (frame.request.subtype === "get_context_usage") {
        answer(frame.request_id, { totalTokens: 2450, maxTokens: 200000, autoCompactThreshold: 167000 });
      } else if (frame.request.subtype === "reload_skills") {
        answer(frame.request_id, { skills: [{ name: "review", description: "Review changes", argumentHint: "" }] });
      } else if (frame.request.subtype === "interrupt") {
        interrupted = true;
        answer(frame.request_id);
        result("interrupt acknowledged");
      } else if (frame.request.subtype === "stop_task") {
        writeFileSync("fixture-stopped.json", JSON.stringify(frame.request.task_id));
        answer(frame.request_id);
      } else {
        answer(frame.request_id);
      }
    } else if (frame.type === "user") {
      writeFileSync("fixture-prompt.json", JSON.stringify(frame));
      if (resume && !existsSync(transcript)) {
        result("No conversation found", true);
        continue;
      }
      const text = frame.message.content.find((block) => block.type === "text")?.text ?? "";
      appendFileSync(transcript, text + "\n");
      if (frame.priority === "now") {
        if (text === "legacy steer") {
          result("", true, { subtype: "error_during_execution", errors: [], terminal_reason: "aborted_streaming" });
          message({ type: "system", subtype: "init" });
          result("unattributed reply");
          continue;
        }
        message({ type: "command_lifecycle", state: "queued", command_uuid: frame.uuid });
        if (text === "hold steer") {
          waitingSteer = frame.uuid;
          result("", true, { subtype: "error_during_execution", errors: [], terminal_reason: "aborted_tools",
            user_message_uuid: initialPrompt });
          continue;
        }
        if (text === "refuse steer") {
          message({ type: "command_lifecycle", state: "started", command_uuid: frame.uuid, parent_tool_use_id: "child" });
          message({ type: "command_lifecycle", state: "started", command_uuid: frame.uuid, isReplay: true });
          message({ type: "command_lifecycle", state: "refused", command_uuid: frame.uuid });
          result("original answer", false, { user_message_uuid: initialPrompt });
          continue;
        }
        if (!waitingSteer) {
          result("", false, { terminal_reason: "aborted_streaming", user_message_uuid: initialPrompt });
          message({ type: "command_lifecycle", state: "started", command_uuid: frame.uuid });
          result("background report", false, { origin: { kind: "task-notification" } });
        }
        const consumed = waitingSteer ? [waitingSteer, frame.uuid] : [frame.uuid];
        waitingSteer = undefined;
        result("received " + text, false, { user_message_uuids: consumed, user_message_uuid: frame.uuid });
        continue;
      }
      message({ type: "system", subtype: "init" });
      initialPrompt = frame.uuid;
      if (text === "await steer") continue;
      if (text === "parallel review") {
        const tasks = ["altitude", "efficiency", "simplification", "reuse"].map(task_id => ({
          task_id, task_type: "local_agent", description: task_id, run_id: "02",
        }));
        const roster = () => message({ type: "system", subtype: "background_tasks_changed", tasks });
        roster();
        for (const task of tasks) {
          message({ type: "system", subtype: "task_started", ...task, is_backgrounded: true });
        }
        result("waiting for four reviews");
        const origin = { kind: "task-notification" };
        message({ type: "system", subtype: "task_notification", task_id: "reuse", run_id: "01", status: "completed" });
        message({ type: "assistant", parent_tool_use_id: "child", message: { content: [{ type: "text", text: "private" }] } });
        while (tasks.length) {
          const { task_id, run_id } = tasks.shift();
          roster();
          message({ type: "system", subtype: "task_notification", task_id, run_id,
            status: task_id === "efficiency" ? "failed" : "completed" });
          if (tasks.length === 2) message({ type: "system", subtype: "init" });
        }
        // The last reports arrived while Claude was still answering the first pair.
        result("two reports received", false, { origin });
        result("", false, { origin, num_turns: 0 });
        message({ type: "system", subtype: "init" });
        result("combined review", false, { origin });
      } else if (text === "wait for agent") {
        message({ type: "system", subtype: "task_started", task_type: "local_agent",
          task_id: "review", is_backgrounded: true });
        result("waiting");
      } else if (text === "foreground review") {
        message({ type: "system", subtype: "task_started", task_type: "local_agent",
          task_id: "old", is_backgrounded: true, isReplay: true });
        message({ type: "system", subtype: "task_started", task_type: "local_agent",
          task_id: "review", is_backgrounded: false });
        message({ type: "system", subtype: "task_notification", task_id: "review", status: "completed" });
        message({ type: "system", subtype: "task_started", task_type: "local_agent", task_id: "legacy" });
        message({ type: "system", subtype: "task_notification", task_id: "legacy", status: "completed" });
        message({ type: "system", subtype: "task_started", task_type: "local_bash",
          task_id: "dev-server", is_backgrounded: true });
        result("done");
      } else if (text === "watch build") {
        const task = { task_type: "local_bash", task_id: "build" };
        const origin = { kind: "task-notification" };
        message({ type: "system", subtype: "background_tasks_changed", tasks: [task] });
        result("build started");
        message({ type: "system", subtype: "background_tasks_changed", tasks: [] });
        message({ type: "system", subtype: "task_notification", task_id: task.task_id, status: "completed" });
        result("", false, { origin, num_turns: 0 });
        message({ type: "assistant", parent_tool_use_id: "child", message: { content: [{ type: "text", text: "private" }] } });
        message({ type: "system", subtype: "init" });
        message({ type: "system", subtype: "status", status: "requesting" });
        result("build done", false, { origin });
      } else if (text === "shell timeouts") {
        const cases = [
          ["Bash", { command: "serve", run_in_background: true, description: "Preview" }],
          ["PowerShell", { command: "watch", run_in_background: true }],
          ["Bash", { command: "build", run_in_background: true, timeout: 45000 }],
          ["PowerShell", { command: "test" }],
        ];
        for (const [tool_name, tool_input] of cases) {
          const hook = preToolHooks.find((entry) => new RegExp(entry.matcher).test(tool_name));
          send({ type: "control_request", request_id: tool_input.command, request: {
            subtype: "hook_callback", callback_id: hook.hookCallbackIds[0],
            input: { hook_event_name: "PreToolUse", tool_name, tool_input },
          } });
        }
      } else if (text === "start shells") {
        const shell = { task_type: "local_bash", task_id: "http" };
        message({ type: "system", subtype: "task_started", ...shell, is_backgrounded: false });
        message({ type: "system", subtype: "task_updated", task_id: shell.task_id, patch: { is_backgrounded: true } });
        message({ type: "system", subtype: "task_started", task_type: "local_bash",
          task_id: "watch", is_backgrounded: true });
        result(String(process.pid));
      } else if (text === "stop watcher") {
        message({ type: "system", subtype: "task_notification", task_id: "watch", status: "completed" });
        result(String(process.pid));
        // The last command leaves after Claude's response. A roster alone
        // must be sufficient even if the individual notification is lost.
        message({ type: "system", subtype: "background_tasks_changed", tasks: [] });
      } else if (text === "workflow controls") {
        message({ type: "system", subtype: "background_tasks_changed", tasks: [{task_id:"release",task_type:"local_workflow",description:"Release"}] });
        request("approve","Bash",{command:"echo fixture"});
      } else if (text === "interact" || text === "interrupt") {
        request("approve", "Bash", { command: "echo fixture" });
        request("question", "AskUserQuestion", {
          questions: [{ question: "Choose options", header: "Options", options: [{ label: "A" }, { label: "B" }], multiSelect: true }],
        });
      } else if (text === "resume dialog") {
        send({ type: "control_request", request_id: "dialog", request: {
          subtype: "request_user_dialog", dialog_kind: "resume_return",
          payload: { sessionAgeMinutes: 45, estimatedTokens: 185000 },
        } });
      } else if (text === "plan") {
        request("plan", "ExitPlanMode", { plan: "Implement the fixture" });
      } else {
        result(readFileSync(transcript, "utf8").trim().replaceAll("\n", " / "));
      }
    } else if (frame.type === "control_response" && !interrupted) {
      decisions[frame.response.request_id] = frame.response.response;
      if (decisions.serve && decisions.watch && decisions.build && decisions.test) {
        writeFileSync("fixture-decisions.json", JSON.stringify(decisions));
        result("shell inputs received");
      } else if (decisions.approve && decisions.question) {
        writeFileSync("fixture-decisions.json", JSON.stringify(decisions));
        result("decisions received");
      } else if (decisions.dialog) {
        writeFileSync("fixture-dialog.json", JSON.stringify(decisions.dialog));
        result("dialog received");
      } else if (decisions.plan) {
        writeFileSync("fixture-decisions.json", JSON.stringify(decisions));
        result("plan decision received");
      }
    }
  }
}
