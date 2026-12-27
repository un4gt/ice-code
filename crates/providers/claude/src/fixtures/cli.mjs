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
  let interrupted = false;

  for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
    const frame = JSON.parse(line);
    if (frame.type === "control_request") {
      if (frame.request.subtype === "initialize") {
        writeFileSync("fixture-initialize.json", JSON.stringify(args));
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
      message({ type: "system", subtype: "init" });
      const text = frame.message.content.find((block) => block.type === "text")?.text ?? "";
      appendFileSync(transcript, text + "\n");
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
      if (decisions.approve && decisions.question) {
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
