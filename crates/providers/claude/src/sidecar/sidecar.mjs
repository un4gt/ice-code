import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { createInterface } from "node:readline";

import { promptContent, questionAnswers, questionsFor } from "./input.mjs";
import { diagnostic, loadSdk, openQuery, probe, untilAbort } from "./sdk.mjs";

const VERSION = 1;
const SKILL_MENTION = /(^|\s)\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)(?=\s|$)/gu;
const FRAME_BYTES = 4 * 1024 * 1024;
const MODES = {
  supervised: "default",
  accept_edits: "acceptEdits",
  auto: "auto",
  full_access: "bypassPermissions",
};

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const host = new AbortController();
let active;

lines.once("close", () => {
  host.abort();
  if (active) {
    active.stopping = true;
    active.controller.abort();
    cancelInteractions(active);
  }
});
process.stdout.once("error", () => lines.close());

function send(frame) {
  if (host.signal.aborted) return;
  const line = JSON.stringify({ v: VERSION, ...frame }) + "\n";
  if (Buffer.byteLength(line) > FRAME_BYTES) throw new Error("Claude sidecar output exceeds the frame limit");
  process.stdout.write(line);
}

function read(line) {
  if (Buffer.byteLength(line) >= FRAME_BYTES) throw new Error("Claude sidecar input exceeds the frame limit");
  const frame = JSON.parse(line);
  if (frame?.v !== VERSION) throw new Error("Unsupported Claude sidecar protocol version");
  return frame;
}

function event(run, kind, fields) {
  send({ type: "event", turn_id: run.id, event: kind, ...fields });
}

function cancelInteractions(run) {
  for (const settle of run.pending.values()) settle(null);
}

function ask(run, signal, kind, fields) {
  if (signal.aborted || run.controller.signal.aborted || run.stopping) return null;
  const id = randomUUID();
  return new Promise((resolve, reject) => {
    const abort = () => settle(null);
    const settle = (answer) => {
      run.pending.delete(id);
      signal.removeEventListener("abort", abort);
      run.controller.signal.removeEventListener("abort", abort);
      resolve(answer);
      event(run, "resolved", { id });
    };
    run.pending.set(id, settle);
    signal.addEventListener("abort", abort, { once: true });
    run.controller.signal.addEventListener("abort", abort, { once: true });
    try {
      event(run, kind, { id, ...fields });
    } catch (error) {
      reject(error);
      settle(null);
    }
  });
}

async function permission(run, mode, tool, input, { signal, toolUseID, decisionReason }) {
  const denied = (message) => ({ behavior: "deny", message, toolUseID });
  if (tool === "AskUserQuestion") {
    const questions = questionsFor(input);
    if (!questions.length) return denied("Claude sent invalid questions");
    const response = await ask(run, signal, "questions", { questions });
    const answers = response?.approved && questionAnswers(questions, response.answers);
    return answers
      ? { behavior: "allow", updatedInput: { ...input, answers }, toolUseID }
      : denied("The user did not answer the questions");
  }
  const detail = input.command ?? input.file_path ?? input.notebook_path ?? input.plan ?? JSON.stringify(input);
  const answer = await ask(run, signal, "approval", {
    tool, detail: `${tool}\n${detail}`, reason: decisionReason,
  });
  if (!answer?.approved) return denied("The user did not approve the tool");
  return {
    behavior: "allow",
    updatedInput: input,
    toolUseID,
    ...(tool === "ExitPlanMode"
      ? { updatedPermissions: [{ type: "setMode", mode, destination: "session" }] }
      : {}),
  };
}

async function resumeDialog(mode, run, request, { signal }) {
  if (request.dialogKind !== "resume_return") throw new Error("Unsupported Claude dialog");
  if (mode === "off") return { behavior: "completed", result: "continue" };
  const { estimatedTokens, sessionAgeMinutes } = request.payload ?? {};
  const details = [
    Number.isFinite(sessionAgeMinutes) && `${Math.max(0, Math.floor(sessionAgeMinutes))} minutes idle`,
    Number.isFinite(estimatedTokens) && `${Math.max(0, Math.floor(estimatedTokens)).toLocaleString("en-US")} estimated tokens`,
  ].filter(Boolean);
  const question = `Compact the previous conversation before resuming${details.length ? " (" + details.join(", ") + ")" : ""}?`;
  const questions = questionsFor({ questions: [{ header: "Resume session", question, options: [
    { label: "Compact", description: "Resume with a summary." },
    { label: "Keep full history", description: "Resume without changing the conversation." },
    { label: "Never ask again", description: "Skip future resume prompts." },
  ] }] });
  const response = await ask(run, signal, "questions", { questions });
  const choice = response?.approved && questionAnswers(questions, response.answers)?.[question];
  if (!choice) return { behavior: "cancelled" };
  const result = choice === "Compact" ? "compact" : choice === "Never ask again" ? "never" : "continue";
  return { behavior: "completed", result };
}

function optionsFor(run, start, sdk) {
  const mode = MODES[start.permissions];
  if (!mode) throw new Error("Invalid Claude permission mode");
  const askFor = start.permissions === "supervised"
    ? ["Bash", "PowerShell", "Edit", "MultiEdit", "Write", "NotebookEdit"]
    : start.permissions === "accept_edits" ? ["Bash", "PowerShell"] : [];
  return {
    ...(start.resume ? { resume: start.session_id } : { sessionId: start.session_id }),
    persistSession: true,
    mcpServers: start.mcp_servers ?? {},
    ...(start.model ? { model: start.model } : {}),
    ...(start.effort ? { effort: start.effort } : {}),
    tools: { type: "preset", preset: "claude_code" },
    systemPrompt: {
      type: "preset",
      preset: "claude_code",
      append: [start.system_instructions, start.output_instructions].filter(Boolean).join("\n\n"),
    },
    includePartialMessages: true,
    permissionMode: start.plan ? "plan" : mode,
    ...(mode === "bypassPermissions" ? { allowDangerouslySkipPermissions: true } : {}),
    settings: {
      ...(start.fast != null ? { fastMode: start.fast } : {}),
      permissions: { ask: [...askFor, "ExitPlanMode"] },
    },
    supportedDialogKinds: ["resume_return"],
    onUserDialog: (request, context) => resumeDialog(sdk.idleCompaction, run, request, context),
    canUseTool: (tool, input, context) => permission(run, mode, tool, input, context),
  };
}

async function* prompt(run, start, content) {
  if (run.stopping || run.controller.signal.aborted) return;
  yield {
    type: "user",
    uuid: run.id,
    session_id: start.session_id,
    parent_tool_use_id: null,
    message: { role: "user", content },
  };
  await untilAbort(run.controller.signal);
}

function sdkMessage(run, start, message) {
  if (message.type === "system") {
    if (message.subtype === "background_tasks_changed") {
      const previous = run.tasks;
      const next = new Map(message.tasks.map(task => [task.task_id, task.task_type]));
      run.tasks = next;
      for (const [taskId, taskType] of previous.entries()) {
        if (!next.has(taskId) && ["local_workflow", "local_agent"].includes(taskType)) {
          event(run, "message", {
            message: { type: "system", subtype: "task_notification", task_id: taskId, status: "completed" },
          });
        }
      }
      for (const task of message.tasks) {
        if (["local_workflow", "local_agent"].includes(task.task_type)) {
          event(run, "message", {message:{type:"system", subtype:"task_started", ...task}});
        }
      }
      for (const id of run.awaited) if (!run.tasks.has(id)) run.awaited.delete(id);
    } else if (message.subtype === "task_started" && message.task_id && message.is_backgrounded !== false) {
      run.tasks.set(message.task_id, message.task_type);
    } else if (message.subtype === "task_notification") {
      run.tasks.delete(message.task_id);
      run.awaited.delete(message.task_id);
    }
    if (
      ["task_started", "task_notification", "compact_boundary"].includes(message.subtype)
      || (message.subtype === "status" && (message.status === "compacting" || message.status == null))
    ) {
      event(run, "message", { message });
    }
  }
  if (message.parent_tool_use_id != null || message.isReplay === true) return;
  if (message.session_id && message.session_id !== start.session_id) {
    throw new Error("Claude returned a different session ID");
  }
  if (!run.confirmed && message.session_id && (
    message.type === "result" || message.type === "system" && message.subtype === "init"
  )) {
    run.confirmed = true;
    event(run, "session", { session_id: message.session_id });
  }

  const { type, uuid } = message;
  if (type === "user") {
    const content = message.message?.content;
    if (!Array.isArray(content)) return;
    const results = content.filter((block) => block.type === "tool_result").map((block) => {
      let text = block.content;
      if (Array.isArray(text)) {
        text = text.filter((part) => part.type === "text").map((part) => part.text).join("\n");
      }
      return {
        type: block.type,
        tool_use_id: block.tool_use_id,
        is_error: block.is_error,
        content: typeof text === "string" && text
          ? Buffer.from(text).subarray(0, 24 * 1024).toString("utf8")
          : undefined,
      };
    });
    if (results.length) event(run, "message", { message: { type, uuid, message: { content: results } } });
  } else if (type === "assistant" || type === "stream_event" || type === "result") {
    event(run, "message", { message });
  }
}

// The summary is computed locally from the last response. A full breakdown
// can make a separate count_tokens request and isn't needed for the meter.
async function contextSummary(runtime) {
  if (typeof runtime.getContextUsage !== "function") return;
  let timer;
  try {
    const summary = await Promise.race([
      runtime.getContextUsage({ detail: "summary" }),
      new Promise(resolve => { timer = setTimeout(resolve, 1000); }),
    ]);
    if (!Number.isSafeInteger(summary?.totalTokens) || summary.totalTokens < 0) return;
    return {
      totalTokens: summary.totalTokens,
      maxTokens: summary.maxTokens,
      autoCompactThreshold: summary.autoCompactEnabled === false ? undefined : summary.autoCompactThreshold,
    };
  } catch {
    // Older CLIs can reject this optional control request.
    return;
  } finally {
    clearTimeout(timer);
  }
}

function resultStatus(result) {
  if (result.subtype === "success" && !result.is_error) return { status: "completed" };
  const message = result.errors?.join("\n") || result.result || `Claude ended with ${result.subtype}`;
  return { status: "failed", message: diagnostic(message) };
}

async function turn(sdk, run, start) {
  let result;
  try {
    const mentions = [...start.text.matchAll(SKILL_MENTION)];
    let leading = start.text;
    let skillCommand;
    if (mentions.length) {
      const inventory = await probe(sdk, run.controller.signal);
      const skills = new Map(inventory.skills.map(skill => [skill.name, skill]));
      const matches = mentions.filter(match => skills.has(match[2]));
      const last = matches.at(-1);
      if (last) {
        const position = last.index + last[1].length;
        skillCommand = "/" + last[2] + start.text.slice(last.index + last[0].length);
        leading = start.text.slice(0, position).trim() ? start.text.replace(
          SKILL_MENTION,
          (token, space, name) => {
            const skill = skills.get(name);
            if (!skill) return token;
            const hint = skill.userInvocationOnly && skill.path && name !== last[2]
              ? " [The user invoked this skill. Follow the instructions at: " + skill.path + "]"
              : "";
            return space + "/" + name + hint;
          },
        ).trimEnd() : "";
      }
    }
    const content = leading.trim() || start.files.length || !skillCommand
      ? await promptContent(leading, start.files, run.controller.signal)
      : [];
    if (skillCommand) content.push({ type: "text", text: skillCommand });
    if (run.stopping) return;
    run.query = openQuery(sdk, prompt(run, start, content), run.controller, optionsFor(run, start, sdk));
    while (true) {
      const next = result ? await Promise.race([run.query.runtime.next(), run.released]) : await run.query.runtime.next();
      if (!next) break;
      if (next.done) throw new Error("Claude CLI closed the stream before sending a result");
      const message = next.value;
      if (message.type === "result") {
        if (message.parent_tool_use_id != null || message.isReplay === true) continue;
        run.resultSeen = true;
        const context = run.stopping || message.is_error ? undefined : await contextSummary(run.query.runtime);
        sdkMessage(run, start, { ...message, iceContextUsage: context });
        result = run.stopping ? { status: "interrupted" } : resultStatus(message);
      } else {
        sdkMessage(run, start, message);
      }
      if (result && (!run.awaited.size || run.stopping)) break;
      if (process.stdout.writableNeedDrain) await once(process.stdout, "drain", { signal: host.signal });
    }
  } catch (error) {
    result = run.stopping
      ? { status: "interrupted" }
      : { status: "failed", message: run.query?.detail(error) ?? diagnostic(error) };
  } finally {
    run.finished = true;
    cancelInteractions(run);
    try {
      if (run.query) await run.query.close();
    } catch (error) {
      send({ type: "error", kind: "initialization", message: diagnostic(error) });
      lines.close();
    }
    if (active === run) active = undefined;
    event(run, "finished", result ?? { status: "interrupted" });
  }
}

function stop(run) {
  if (run.finished || run.stopping) return;
  run.stopping = true;
  cancelInteractions(run);
  if (!run.query) run.controller.abort();
  else void run.query.runtime.interrupt().catch(() => run.controller.abort());
}

async function main() {
  const commands = lines[Symbol.asyncIterator]();
  const first = await commands.next();
  if (first.done) return;
  const boot = read(first.value);
  if (boot.type !== "boot") throw new Error("Expected a Claude sidecar boot frame");
  const sdk = await loadSdk(boot.claude_path, boot.cwd, host.signal, boot.sensitive_names);
  sdk.pinnedAliases = boot.pinned_aliases ?? [];
  sdk.launchArgs = boot.launch_args ?? [];
  sdk.autoCompactWindow = boot.auto_compact_window;
  sdk.idleCompaction = boot.idle_compaction;
  send({ type: "hello", sdk_version: sdk.sdkVersion, cli_version: sdk.cliVersion });
  if (boot.probe) {
    send({ type: "models", ...await probe(sdk, host.signal) });
    return;
  }
  for await (const line of commands) {
    const frame = read(line);
    switch (frame.type) {
      case "start": {
        if (active) throw new Error("Claude already has an active turn");
        const run = { id: frame.turn_id, controller: new AbortController(), pending: new Map(), tasks: new Map(), awaited: new Set() };
        run.released = new Promise(resolve => { run.release = resolve; });
        active = run;
        run.done = turn(sdk, run, frame);
        break;
      }
      case "respond":
        if (active?.id === frame.turn_id) active.pending.get(frame.id)?.(frame);
        break;
      case "interrupt":
        if (active?.id === frame.turn_id) stop(active);
        break;
      case "background": {
        const run = active;
        if (run?.id !== frame.turn_id) break;
        try {
          let result = {};
          const cmd = frame.command;
          if (cmd.kind === "stop_workflow") {
            if (run.tasks.get(cmd.id) !== "local_workflow") throw Error("No active workflow with that task id");
            await run.query.runtime.stopTask(cmd.id);
          } else {
            const matched = cmd.ids.filter(id => run.tasks.has(id));
            for (const id of matched) {
              if (cmd.waiting) run.awaited.add(id);
              else run.awaited.delete(id);
            }
            result = { matched, unmatched: cmd.ids.filter(id => !run.tasks.has(id)) };
            if (!cmd.waiting && !run.awaited.size && run.resultSeen) run.release();
          }
          event(run, "background_reply", {request_id: frame.request_id, result});
        } catch (error) {
          event(run, "background_reply", {request_id: frame.request_id, error: diagnostic(error)});
        }
        break;
      }
      default:
        throw new Error("Unexpected Claude sidecar command");
    }
  }
}

try {
  await main();
} catch (error) {
  send({ type: "error", kind: error.kind ?? "initialization", message: diagnostic(error) });
} finally {
  lines.close();
  await active?.done;
  process.stdin.pause();
}
