// Synthetic Ice protocol v1 peer. Tests both directions without the SDK or credentials.
import { spawn } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { basename, resolve } from "node:path";
import { createInterface } from "node:readline";

let active;
let hanging = false;
let ownsServer = false;
const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (type, fields = {}) => process.stdout.write(JSON.stringify({ v: 1, type, ...fields }) + "\n");

function event(turn, event, fields = {}) {
  send("event", { turn_id: turn.turn_id, event, ...fields });
}

function message(turn, message) {
  event(turn, "message", { message });
}

function finish(turn, status, reason) {
  active = undefined;
  event(turn, "finished", { status, message: reason });
  event(turn, "finished", { status: "failed", message: "duplicate terminal must be ignored" });
}

function answer(turn, text) {
  message(turn, { type: "stream_event", event: { type: "message_start", message: { id: "message" } } });
  message(turn, {
    type: "stream_event",
    event: { type: "content_block_delta", index: 1, delta: { type: "text_delta", text: text.slice(0, 2) } },
  });
  for (const uuid of ["assistant-1", "assistant-2"]) {
    message(turn, {
      type: "assistant", uuid, message: { id: "message", content: [{ type: "text", text }] },
    });
  }
  message(turn, {
    type: "assistant", message: { content: [{ type: "tool_use", id: "tool", name: "Bash", input: { command: "echo fixture" } }] },
  });
  message(turn, {
    type: "user", message: { content: [{ type: "tool_result", tool_use_id: "tool", content: "fixture" }] },
  });
  message(turn, {
    type: "result", subtype: "success", result: text, is_error: false,
    usage: { input_tokens: 3, cache_creation_input_tokens: 4, cache_read_input_tokens: 2, output_tokens: 5 },
  });
  finish(turn, "completed");
}

function start(turn) {
  const transcript = resolve(`fixture-${turn.session_id}.txt`);
  if (turn.resume && !existsSync(transcript)) {
    finish(turn, "failed", "fixture resume transcript not found");
    return;
  }
  appendFileSync(transcript, turn.text + "\n");
  event(turn, "session", { session_id: turn.session_id });
  if (turn.text === "watch build") {
    event(turn, "finished", { status: "completed", background_commands: true });
    event(turn, "background_wake");
  } else if (turn.text === "serve" || turn.text === "check server") {
    ownsServer = true;
    appendFileSync("server-owner", process.pid + "\n");
    event(turn, "finished", { status: "completed", background_commands: true });
    active = undefined;
  } else if (turn.text === "crash") {
    process.stderr.write("x".repeat(96 * 1024) + "\nfixture died before result\n", () => process.exit(23));
  } else if (turn.text === "malformed") {
    process.stdout.write('{"v":1,"type":"nonsense"}\n');
  } else if (turn.text === "hang") {
    hanging = true;
    spawn(process.execPath, ["-e", `
      const fs = require("node:fs");
      setInterval(() => fs.appendFileSync("heartbeat", "."), 30);
    `], { windowsHide: true, stdio: "ignore" });
    event(turn, "approval", { id: "waiting", tool: "Bash", detail: "hang" });
  } else if (turn.text === "hold") {
    event(turn, "approval", { id: "waiting", tool: "Bash", detail: "hold" });
  } else if (turn.text === "interactive") {
    event(turn, "approval", { id: "decline", tool: "Bash", detail: "echo fixture" });
    event(turn, "approval", { id: "accept", tool: "Edit", detail: "fixture.txt" });
    event(turn, "questions", {
      id: "question",
      questions: [{ id: "0", question: "Choose", options: [{ label: "A" }, { label: "B" }], multiSelect: true }],
    });
  } else {
    answer(turn, readFileSync(transcript, "utf8").trim().split("\n").join(" / "));
  }
}

const responses = new Map();
for await (const line of lines) {
  const frame = JSON.parse(line);
  if (frame.v !== 1) throw new Error("Expected Ice protocol v1");
  if (frame.type === "boot") {
    if (resolve(frame.cwd).toLowerCase() !== process.cwd().toLowerCase()) throw new Error("Expected connected cwd");
    const mode = basename(frame.claude_path ?? "");
    if (mode === "bad-protocol") {
      process.stdout.write('{"v":2,"type":"hello","sdk_version":"0.3.321","cli_version":"2.1.321"}\n');
      continue;
    }
    send("hello", { sdk_version: mode === "bad-sdk" ? "0.2.111" : "0.3.321", cli_version: "2.1.321" });
    if (frame.probe) {
      if (mode === "no-auth") send("error", { kind: "auth", message: "No credentials configured" });
      else send("models", { models: [
        { value: "default", displayName: "Default Claude", supportsEffort: true, supportedEffortLevels: ["low", "xhigh", "max", "unknown"], defaultEffortLevel: "xhigh" },
        { value: "custom", displayName: "Custom Claude", supportsEffort: false, supportedEffortLevels: ["high"], supportsFastMode: true },
        { value: "custom", displayName: "Duplicate" },
      ] });
    }
  } else if (frame.type === "start") {
    responses.clear();
    active = frame;
    start(frame);
  } else if (frame.type === "continue_wake" && frame.previous_turn_id === active?.turn_id) {
    active = { ...active, turn_id: frame.turn_id };
    event(active, "approval", { id: "deploy", tool: "Bash", detail: "check build" });
  } else if (frame.type === "interrupt" && frame.turn_id === active?.turn_id && !hanging) {
    finish(active, "interrupted");
  } else if (frame.type === "respond" && frame.turn_id === active?.turn_id) {
    if (frame.id === "deploy" && frame.approved) {
      answer(active, "build checked");
      continue;
    }
    if (responses.has(frame.id)) throw new Error("Duplicate response");
    responses.set(frame.id, frame);
    if (responses.size === 3) {
      const choice = responses.get("question")?.answers?.["0"]?.answers;
      if (responses.get("accept")?.approved && responses.get("decline")?.approved === false
          && choice?.join(",") === "A,B") answer(active, "decisions correlated");
      else finish(active, "failed", "fixture received wrong decisions");
    }
  }
}
if (hanging) setInterval(() => {}, 1000);
if (ownsServer) appendFileSync("server-closed", process.pid + "\n");
