import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import { isDeepStrictEqual } from "node:util";

import { promptContent, questionAnswers, questionsFor } from "./input.mjs";
import { diagnostic, loadSdk, openQuery, probe } from "./sdk.mjs";

const VERSION = 1;
const SKILL_MENTION = /(^|\s)\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)(?=\s|$)/gu;
const FRAME_BYTES = 4 * 1024 * 1024;
const BACKGROUND_SHELL_TIMEOUT_MS = 2 * 60 * 60 * 1000;
const WAKE_START_TIMEOUT_MS = 30_000;
// Leave room for the reply before the host's 25 second submission deadline.
const STEER_PREPARE_TIMEOUT_MS = 20_000;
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
    active.wake?.resolve(false);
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

async function ask(run, signal, kind, fields) {
  if (run.parked && !await offerWake(run)) return null;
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

// BASH_DEFAULT_TIMEOUT_MS would also change when a foreground command times out.
// Only supply the missing tool input. Claude still makes the permission decision.
async function backgroundShellTimeout({ tool_name, tool_input }) {
  if ((tool_name !== "Bash" && tool_name !== "PowerShell")
      || tool_input?.run_in_background !== true || tool_input.timeout !== undefined) {
    return {};
  }
  return {
    hookSpecificOutput: {
      hookEventName: "PreToolUse",
      updatedInput: { ...tool_input, timeout: BACKGROUND_SHELL_TIMEOUT_MS },
    },
  };
}

const agentInstructions = [
  "For native Claude Agent calls set run_in_background:false. Launch independent foreground reviews together.",
  "If a native agent is already running in the background, its completion arrives automatically. Do other useful work or yield for the notification. Never run sleep, Start-Sleep, polling commands or timers to wait for an agent.",
].join(" ");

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
    hooks: {
      PreToolUse: [{ matcher: "^(Bash|PowerShell)$", hooks: [backgroundShellTimeout] }],
    },
    systemPrompt: {
      type: "preset",
      preset: "claude_code",
      append: [
        start.system_instructions,
        agentInstructions,
        start.mcp_servers?.["ice-code"] && "For background agents use delegate_task instead of a background Agent. Start asynchronous delegates before foreground agents. Only use ice_thread_wait for ICE threads, never for a native Agent task ID.",
        start.output_instructions,
      ].filter(Boolean).join("\n\n"),
    },
    includePartialMessages: true,
    permissionMode: start.plan ? "plan" : mode,
    ...(mode === "bypassPermissions" ? { allowDangerouslySkipPermissions: true } : {}),
    settings: {
      // Claude Code gives this variable priority over the SDK's --effort flag.
      ...(start.effort ? { env: { CLAUDE_CODE_EFFORT_LEVEL: start.effort } } : {}),
      ...(start.fast != null ? { fastMode: start.fast } : {}),
      permissions: { ask: [...askFor, "ExitPlanMode"] },
    },
    supportedDialogKinds: ["resume_return"],
    onUserDialog: (request, context) => resumeDialog(sdk.idleCompaction, run, request, context),
    canUseTool: (tool, input, context) => permission(run, mode, tool, input, context),
  };
}

function hasBackgroundShell(run) {
  for (const task of run.tasks.values()) {
    if (task.task_type === "local_bash" && task.confirmedBackground && task.background && !task.ended) {
      return true;
    }
  }
  return false;
}

function isAgent(task) {
  return task.task_type === "local_agent" || task.task_type === "local_workflow";
}

function waitingFor(task) {
  if (!task.background || task.ended) return false;
  // A nested agent reports to its own caller. Long-running shells and monitors
  // must never keep the parent turn open unless the user explicitly asks.
  return task.waiting ?? (isAgent(task) && !task.nested && !task.ambient);
}

function hasWaitingTask(run) {
  for (const task of run.tasks.values()) {
    if (waitingFor(task)) return true;
  }
  return false;
}

function leaveBackground(run, task) {
  if (task.task_type === "local_bash" && task.background && task.confirmedBackground) {
    // The last shell can leave the roster just before the root result.
    run.shellReport = true;
  }
  // Older CLIs omit is_backgrounded. A task that both started and ended
  // before the result, without ever appearing in the roster, may be foreground.
  if (!run.parked && waitingFor(task) && isAgent(task) && (task.confirmedBackground || run.betweenResults)) {
    // A report delivered during a response may already be part of it. One
    // delivered after its result still needs a new response from the parent.
    run.pendingReport = run.betweenResults ? "after-result" : "during-response";
  }
  task.background = false;
}

function observeTask(run, message, roster = false) {
  const { task_id: id, run_id: runId } = message;
  if (!id) return;
  let task = run.tasks.get(id);
  // SendMessage can resume a task with the same task_id and a new run_id.
  if (task?.runId && runId && runId < task.runId) return;
  if (roster || message.subtype === "task_started") {
    if (task?.ended && ((roster && !runId) || (runId && task.runId === runId))) return;
    // A foreground Bash command can be moved to the background at its timeout.
    if (!isAgent(message) && message.task_type !== "local_bash" && message.is_backgrounded === false) return;
    if (!task || task.ended || (runId && task.runId && runId !== task.runId)) {
      task = {};
      run.tasks.set(id, task);
    }
    task.runId = runId ?? task.runId;
    task.task_type = message.task_type ?? task.task_type;
    task.background = roster || message.is_backgrounded !== false;
    task.confirmedBackground ||= roster || message.is_backgrounded === true;
    task.nested ||= Boolean(message.parent_task_id || message.parent_tool_use_id || message.spawn_depth > 1);
    task.ambient = Boolean(message.ambient || message.skip_transcript);
    if (!run.parked && isAgent(task)
        && (!task.reported || task.parent !== message.parent_task_id || task.title !== message.description)) {
      task.reported = true;
      task.parent = message.parent_task_id;
      task.title = message.description;
      event(run, "message", { message: {
        type: "system", subtype: "task_started", task_id: id, task_type: task.task_type,
        parent_task_id: task.parent, description: task.title,
      } });
    }
  } else if (task && !task.ended) {
    if (message.subtype === "task_updated") {
      if (message.patch?.is_backgrounded) {
        task.background = true;
        task.confirmedBackground = true;
      }
      if (["completed", "failed", "killed"].includes(message.patch?.status)) {
        leaveBackground(run, task);
      }
    } else if (message.subtype === "task_notification") {
      leaveBackground(run, task);
      task.ended = true;
      if (!run.parked && isAgent(task)) {
        event(run, "message", { message: {
          type: "system", subtype: "task_notification", task_id: id, status: message.status,
        } });
      }
    }
  }
}

function sdkMessage(run, start, message) {
  if (message.type === "system") {
    if (message.subtype === "background_tasks_changed") {
      const live = new Set(message.tasks.map(task => task.task_id));
      for (const task of message.tasks) observeTask(run, task, true);
      // The snapshot may precede the actual terminal notification. It says
      // nothing about success, failure or cancellation.
      for (const [id, task] of run.tasks) {
        if (!live.has(id) && task.background) leaveBackground(run, task);
      }
    } else if (["task_started", "task_updated", "task_notification"].includes(message.subtype)) {
      observeTask(run, message);
    }
    if (!run.parked && (
      message.subtype === "compact_boundary"
      || (message.subtype === "status" && (message.status === "compacting" || message.status == null))
    )) {
      event(run, "message", { message });
    }
  }
  if (run.parked || message.parent_tool_use_id != null) return;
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

// Claude emits a result for each response on a streaming-input query. Once
// the last task leaves, bound only the wait for the next response to START.
// Neither running agents nor an active model response have this deadline.
async function nextAfterResult(run) {
  const waiting = hasWaitingTask(run);
  if (run.stopping || (!waiting && !run.pendingReport && !run.steers.size)) return;
  if (waiting) run.wakeDeadline = undefined;
  let timer;
  try {
    const released = new Promise((resolve, reject) => {
      run.release = resolve;
      if (!waiting) {
        run.wakeDeadline ??= Date.now() + WAKE_START_TIMEOUT_MS;
        timer = setTimeout(() => {
          if (run.steers.size) reject(new Error(
            "Claude did not confirm the follow-up. Check the conversation before sending it again.",
          ));
          else if (run.pendingReport === "during-response") resolve();
          else reject(new Error(
            "Claude did not resume after its background tasks ended. Ask Claude to continue in this session.",
          ));
        }, run.wakeDeadline - Date.now());
      }
    });
    // A released wait may leave a read in flight. Keep it for the idle listener.
    run.read ??= run.query.runtime.next();
    return await Promise.race([run.read, released]);
  } finally {
    clearTimeout(timer);
    run.release = undefined;
  }
}

async function preparePrompt(sdk, run, start) {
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
  return {
    type: "user",
    uuid: start.turn_id,
    session_id: start.session_id,
    parent_tool_use_id: null,
    message: { role: "user", content },
  };
}

async function steer(sdk, run, frame) {
  const reply = (error) => send({
    type: "event", turn_id: frame.turn_id, event: "steer_reply", message_id: frame.message_id, error,
  });
  const available = () => run && run.id === frame.turn_id && !run.stopping && !run.finished && !run.parked;
  const closed = "Claude is no longer accepting follow-ups for this turn.";
  if (!available()) return reply(closed);
  const uuid = randomUUID();
  let timer;
  try {
    // Wait for the first prompt too. If preparation times out, no late write
    // may reach Claude after the host has retained the message for retry.
    const [, prompt] = await Promise.race([
      Promise.all([run.starting, preparePrompt(sdk, run, {
        ...frame, turn_id: uuid, session_id: run.config.session_id,
      })]),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("Timed out preparing the Claude follow-up.")),
          STEER_PREPARE_TIMEOUT_MS);
      }),
    ]);
    if (!available() || !run.query || !run.input.writable) return reply(closed);
    run.input.write({ ...prompt, priority: "now" });
    run.steers.set(uuid, { messageId: frame.message_id });
    run.awaitingPrompt = true;
    reply();
  } catch (error) {
    reply(diagnostic(error));
  } finally {
    clearTimeout(timer);
  }
}

function observeSteers(run, message) {
  if (!run.steers.size || run.stopping || message.parent_tool_use_id != null) return;
  if (message.origin?.kind === "task-notification") return;
  const lifecycle = message.type === "command_lifecycle";
  if (lifecycle && message.state !== "started") {
    if (["discarded", "cancelled", "refused"].includes(message.state)) {
      run.steers.delete(message.command_uuid);
    }
    return;
  }
  // Queued and completed lifecycle events alone do not establish consumption.
  // Claude can fold several prompts into a single response.
  const ids = Array.isArray(message.user_message_uuids) ? message.user_message_uuids
    : [lifecycle ? message.command_uuid : message.user_message_uuid];
  for (const id of ids) {
    const steer = run.steers.get(id);
    if (!steer) continue;
    run.steers.delete(id);
    event(run, "input_included", { message_id: steer.messageId });
    run.betweenResults = false;
    run.wakeDeadline = undefined;
  }
}

// Only the prompt may change on an existing SDK query. In particular, a new
// permission mode or MCP configuration must not inherit the previous policy.
function queryConfig({ turn_id, text, files, resume, ...config }) {
  return config;
}

// A task notification is input to the existing CLI, not a new user prompt.
// Hold its first root frame until ICE gives it an owner, including approvals.
function offerWake(run) {
  if (run.finished || run.stopping || run.controller.signal.aborted) return false;
  if (!run.wake) {
    let resolve;
    const accepted = new Promise(settle => { resolve = settle; });
    run.wake = { accepted, resolve };
    event(run, "background_wake", {});
  }
  return run.wake.accepted;
}

function resumeQuery(run, turnId, prompt) {
  run.id = turnId;
  run.parked = false;
  run.confirmed = false;
  run.shellReport = false;
  run.wakeDeadline = undefined;
  run.awaitingPrompt = Boolean(prompt);
  run.wake?.resolve(true);
  run.wake = undefined;
  if (prompt) run.input.write(prompt);
}

function nextMessage(run) {
  if (run.betweenResults) return nextAfterResult(run);
  run.read ??= run.query.runtime.next();
  if (!run.parked || hasBackgroundShell(run)) {
    run.wakeDeadline = undefined;
    return run.read;
  }
  // An empty roster often arrives before task_notification, init and the
  // response. Bound only this gap, never the running command or response.
  run.wakeDeadline ??= Date.now() + WAKE_START_TIMEOUT_MS;
  let timer;
  return Promise.race([
    run.read,
    new Promise(resolve => {
      timer = setTimeout(() => {
        if (run.parked && !run.wake) resolve();
      }, run.wakeDeadline - Date.now());
    }),
  ]).finally(() => clearTimeout(timer));
}

async function turn(sdk, run, start) {
  let result;
  try {
    run.starting = preparePrompt(sdk, run, start);
    const prompt = await run.starting;
    run.starting = undefined;
    if (run.stopping) return;
    run.input = new PassThrough({ objectMode: true });
    run.input.write(prompt);
    run.query = openQuery(sdk, run.input, run.controller, optionsFor(run, start, sdk));
    while (true) {
      const next = await nextMessage(run);
      if (!next) {
        if (run.parked || run.stopping || (!hasBackgroundShell(run) && !run.shellReport)) break;
        // Finish the ICE turn without ending the SDK input stream. The same
        // reader continues to observe task exits until the next user message.
        run.parked = true;
        run.shellReport = false;
        run.betweenResults = false;
        run.pendingReport = undefined;
        run.wakeDeadline = undefined;
        for (const [id, task] of run.tasks) {
          if (!task.background || task.ended) run.tasks.delete(id);
        }
        cancelInteractions(run);
        event(run, "finished", { ...result, background_commands: true });
        continue;
      }
      run.read = undefined;
      if (next.done) throw new Error("Claude CLI closed the stream before sending a result");
      const message = next.value;
      if (message.isReplay === true || (message.type === "result" && message.parent_tool_use_id != null)) continue;
      if (message.session_id && message.session_id !== start.session_id) {
        if ((message.type === "system" && message.subtype === "init") || message.type === "result") {
          throw new Error("Claude returned a different session ID");
        }
        continue;
      }
      const notification = message.type === "result" && message.origin?.kind === "task-notification";
      // A zero-turn acknowledgement can arrive before the actual wake.
      if (notification && message.subtype === "success" && !message.is_error
          && message.num_turns === 0 && message.result === "") continue;
      if (run.parked) {
        const rootResponse = message.parent_tool_use_id == null && (
          message.type === "assistant" || message.type === "stream_event" || notification
          || message.type === "system" && message.status === "requesting"
        );
        if (!rootResponse) {
          sdkMessage(run, start, message);
          continue;
        }
        if (!await offerWake(run)) break;
      }
      observeSteers(run, message);
      if (message.type === "result") {
        // If a user message won the race, the preceding wake cannot finish it.
        if (notification && run.awaitingPrompt && !run.stopping) {
          sdkMessage(run, start, message);
          continue;
        }
        // Some CLIs send only a result, without init or a streamed response.
        // Do not consume notifications that arrived during an earlier response.
        if (run.betweenResults) {
          run.pendingReport = undefined;
          run.wakeDeadline = undefined;
        }
        run.betweenResults = true;
        // Priority "now" can abort the previous segment before Claude starts
        // the next prompt. This result still contributes usage to the same ICE turn.
        const replaced = run.steers.size > 0 && !notification
          && ["aborted_streaming", "aborted_tools"].includes(message.terminal_reason);
        if (replaced || message.queued_turn_count > 0) {
          for (const steer of run.steers.values()) steer.awaitingNextResult = true;
        } else if (!notification && !message.user_message_uuid && !message.user_message_uuids?.length) {
          // Older CLIs can finish the replacement response without echoing
          // any UUID. End the wait, but leave these inputs unconfirmed in ICE.
          for (const [id, steer] of run.steers) {
            if (steer.awaitingNextResult) run.steers.delete(id);
          }
        }
        run.awaitingPrompt = run.steers.size > 0;
        result = replaced ? { status: "completed" } : resultStatus(message);
        if (run.stopping) result = { status: "interrupted" };
        const context = result.status === "completed" && !run.steers.size && !hasWaitingTask(run) && !run.pendingReport
          ? await contextSummary(run.query.runtime) : undefined;
        sdkMessage(run, start, { ...message, iceContextUsage: context });
        if (result.status !== "completed") break;
      } else {
        if (run.betweenResults && message.parent_tool_use_id == null && (
          message.type === "assistant" || message.type === "stream_event"
          || message.type === "system" && (message.subtype === "init" || message.status === "requesting")
        )) {
          run.betweenResults = false;
          run.pendingReport = undefined;
          run.wakeDeadline = undefined;
        }
        sdkMessage(run, start, message);
      }
      if (process.stdout.writableNeedDrain) await once(process.stdout, "drain", { signal: host.signal });
    }
  } catch (error) {
    result = run.stopping
      ? { status: "interrupted" }
      : { status: "failed", message: run.query?.detail(error) ?? diagnostic(error) };
  } finally {
    run.finished = true;
    run.wake?.resolve(false);
    cancelInteractions(run);
    run.input?.end();
    try {
      if (run.query) await run.query.close();
    } catch (error) {
      send({ type: "error", kind: "initialization", message: diagnostic(error) });
      lines.close();
    }
    if (active === run) active = undefined;
    if (run.parked) event(run, "background_finished", result?.status === "failed" ? { failed: true } : {});
    else event(run, "finished", run.stopping ? { status: "interrupted" } : result);
  }
}

function stop(run) {
  if (run.finished || run.stopping) return;
  run.stopping = true;
  cancelInteractions(run);
  run.release?.();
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
        const previous = active;
        if (previous?.parked && !previous.finished && frame.resume
            && isDeepStrictEqual(previous.config, queryConfig(frame))) {
          const prompt = await preparePrompt(sdk, previous, frame);
          if (previous.parked && !previous.finished && !previous.stopping) {
            resumeQuery(previous, frame.turn_id, prompt);
            break;
          }
        }
        if (previous?.parked) {
          previous.wake?.resolve(false);
          if (!previous.finished) previous.controller.abort();
          await previous.done;
        }
        if (active) throw new Error("Claude already has an active turn");
        const run = {
          id: frame.turn_id,
          config: queryConfig(frame),
          controller: new AbortController(),
          pending: new Map(),
          steers: new Map(),
          tasks: new Map(),
        };
        active = run;
        run.done = turn(sdk, run, frame);
        break;
      }
      case "steer":
        await steer(sdk, active, frame);
        break;
      case "continue_wake":
        if (!active?.parked || !active.wake || active.id !== frame.previous_turn_id) {
          throw new Error("Claude background response is no longer available");
        }
        resumeQuery(active, frame.turn_id);
        break;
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
            const task = run.tasks.get(cmd.id);
            if (task?.task_type !== "local_workflow" || !task.background || task.ended) {
              throw Error("No active workflow with that task id");
            }
            await run.query.runtime.stopTask(cmd.id);
          } else {
            const matched = [];
            const unmatched = [];
            for (const id of cmd.ids) {
              const task = run.tasks.get(id);
              if (task?.background && !task.ended) {
                task.waiting = cmd.waiting;
                matched.push(id);
              } else {
                unmatched.push(id);
              }
            }
            result = { matched, unmatched };
            if (matched.length && !cmd.waiting && !hasWaitingTask(run) && !run.pendingReport && !run.steers.size) {
              run.release?.();
            }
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
