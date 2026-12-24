#!/usr/bin/env node
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { randomUUID } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");
const { pathToFileURL } = require("node:url");

const [, , ...args] = process.argv;
if (args.includes("--version")) {
  console.error(process.env.ICE_PI_FIXTURE_VERSION ?? "v1.7.3");
  process.exit(0);
}

const log = (frame) => fs.appendFileSync(process.env.ICE_PI_FIXTURE_LOG, JSON.stringify(frame) + "\n");
const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\r\n");
const event = (type, fields = {}) => send({ type, ...fields });
const reply = (request, data, success = true) => send({
  id: request.id, type: "response", command: request.type, success, data,
  error: success ? undefined : "private-fixture-token",
});

assert.deepEqual(args.slice(args.indexOf("--mode"), args.indexOf("--mode") + 2), ["--mode", "rpc"]);
log({ type: "launch", args, cwd: process.cwd() });
const probing = args.includes("--no-session");
if (probing) assert.ok(args.includes("--offline"));

const commands = new Map();
const hooks = new Map();
let tools = [];
let confirmTool;
const extensionPath = args.lastIndexOf("--extension");
const extensionReady = extensionPath < 0 || process.env.ICE_PI_FIXTURE_SKIP_EXTENSION ? Promise.resolve() :
  import(pathToFileURL(args[extensionPath + 1]).href)
    .then(({ default: load }) => load({
      registerCommand: (name, command) => commands.set(name, command),
      on: (name, hook) => hooks.set(name, hook),
      getAllTools: () => tools,
    }));

let sessionId = randomUUID();
let sessionFile = probing ? undefined : path.join(args[args.indexOf("--session-dir") + 1], `fixture_${sessionId}.jsonl`);
let model;
let thinkingLevel = "off";
let busy = false;
let compacted = false;
let resumed = false;
let hung = false;
let prompt;
const steers = [];
const models = [
  { provider: "group/region", id: "beta", name: "图像", input: ["text", "image"], reasoning: true, thinkingLevelMap: { off: null, minimal: null, medium: null, high: null, xhigh: "xhigh", max: "max" }, serviceTiers: [{id:"priority"}] },
  { provider: "group", id: "region/beta", name: "文本", input: ["text"] },
  { provider: "fixture", id: "unavailable", name: "不可用", input: ["text"] },
];
if (!process.env.ICE_PI_FIXTURE_EMPTY) model = models[1];

function writeSession(message) {
  if (!fs.existsSync(sessionFile)) {
    const header = { type: "session", version: 3, id: sessionId, cwd: process.cwd() };
    fs.writeFileSync(sessionFile, JSON.stringify(header) + "\n");
  }
  fs.appendFileSync(sessionFile, JSON.stringify({ type: "message", message }) + "\n");
}

function start(request) {
  compacted = false;
  busy = true;
  reply(request, { disposition: "started" });
  event("agent_start");
}

function finish(text, stopReason = "stop", retry) {
  const message = {
    role: "assistant",
    stopReason,
    errorMessage: stopReason === "error" ? "private-fixture-token" : undefined,
    content: [{ type: "text", text }, { type: "thinking", thinking: "完整思考" }],
    usage: { input: 7, output: 3, cacheRead: 2, cacheWrite: 1 },
  };
  event("message_start", { message: { role: "assistant" } });
  event("message_update", { assistantMessageEvent: { type: "thinking_delta", contentIndex: 1, delta: "思考" } });
  const update = { type: "message_update", assistantMessageEvent: { type: "text_delta", contentIndex: 0, delta: "片\u2028段\u2029" } };
  const bytes = Buffer.from(JSON.stringify(update) + "\r\n");
  const midCodepoint = bytes.indexOf(Buffer.from("片")) + 1;
  process.stdout.write(bytes.subarray(0, midCodepoint));
  setTimeout(() => {
    process.stdout.write(bytes.subarray(midCodepoint));
    const tool = { toolCallId: "tool-1", toolName: "edit" };
    event("tool_execution_start", { ...tool, args: { path: "说明.md", edits: [{ oldText: "旧", newText: "新" }] } });
    event("tool_execution_update", { ...tool, partialResult: { content: [{ type: "text", text: "partial" }] } });
    event("tool_execution_end", { ...tool, result: { details: { diff: "-旧\n+新" } }, isError: false });
    event("message_end", { message });
    event("message_end", { message });
    event("turn_end", { message, toolResults: [] });
    event("agent_end", { messages: [message], willRetry: Boolean(retry) });
    writeSession(message);
    setTimeout(() => {
      if (retry) { retry(); return; }
      busy = false;
      event("agent_settled", { aborted: false });
      event("agent_settled", { aborted: false });
    }, 100);
  }, 20);
}

function dialog(id, method, fields = {}) {
  event("extension_ui_request", { id, method, title: `扩展 ${method}`, ...fields });
}

const input = readline.createInterface({ input: process.stdin });
input.on("close", () => { if (!hung) process.exit(0); });
input.on("line", async (line) => {
  await extensionReady;
  const request = JSON.parse(line);
  log(request);
  switch (request.type) {
    case "get_commands":
      reply(request, { commands: [
        ...Array.from(commands.keys(), name => ({ name, source: "extension", sourceInfo: {path: args[extensionPath + 1]} })),
        { name: "review", source: "extension" },
        { name: "skill:guide", source: "skill", sourceInfo: { path: path.join(process.cwd(), "SKILL.md") } },
      ] });
      break;
    case "compact":
      compacted = true;
      reply(request, { summary: "Fixture summary" });
      break;
    case "get_session_stats":
      reply(request, { sessionId, contextUsage: {
        tokens: compacted ? null : fs.existsSync(sessionFile) ? 321 : 0,
        contextWindow: model === models[0] ? 1000000 : 200000,
      } });
      break;
    case "get_state":
      if (process.env.ICE_PI_FIXTURE_GATE) {
        while (!fs.existsSync(process.env.ICE_PI_FIXTURE_GATE)) await new Promise(resolve => setTimeout(resolve, 10));
      }
      reply(request, { model, thinkingLevel, sessionId, sessionFile, isStreaming: busy, isCompacting: false, pendingMessageCount: 0 });
      break;
    case "get_available_models":
      reply(request, process.env.ICE_PI_FIXTURE_INVALID_MODELS ? "invalid directory" : { models: model ? models : [] });
      break;
    case "set_model": {
      const selected = models.find(({ provider, id }) => provider === request.provider && id === request.modelId);
      if (!selected || selected === models[2]) { reply(request, undefined, false); break; }
      model = selected;
      thinkingLevel = model === models[0] ? "xhigh" : "off";
      reply(request, model);
      break;
    }
    case "get_available_thinking_levels":
      reply(request, { levels: model === models[0] ? ["low", "xhigh", "max"] : ["off"] });
      break;
    case "set_thinking_level":
      thinkingLevel = request.level;
      reply(request);
      break;
    case "switch_session": {
      const [header, ...history] = fs.readFileSync(request.sessionPath, "utf8").trim().split("\n");
      ({ id: sessionId } = JSON.parse(header));
      sessionFile = request.sessionPath;
      resumed = history.length > 0;
      reply(request, { cancelled: false });
      break;
    }
    case "prompt":
      if (request.message.startsWith("tool:")) {
        const [, name, source] = request.message.split(":");
        const builtin = name === "tool_search" ? "builtin:tool-search" : `builtin:${name}`;
        tools = [{ name, sourceInfo: { path: source === "extension" ? "custom.js" : builtin } }];
        const input = { command: "echo fixture" };
        const ui = {
          confirm: (title, message) => new Promise(resolve => {
            confirmTool = resolve;
            dialog("tool", "confirm", { title, message });
          }),
        };
        const result = await hooks.get("tool_call")({ toolName: name, input }, { ui });
        log({ type: "tool_decision", name, blocked: result?.block === true });
        writeSession({ role: "user", content: request.message });
        reply(request, { disposition: "handled" });
        break;
      }
      if (request.message.startsWith("/ice-service-tier")) {
        const [name, tier = ""] = request.message.slice(1).split(" ");
        await commands.get(name).handler(tier, { model });
        reply(request, { disposition: "handled" });
        break;
      }
      const payload = { reasoning: thinkingLevel };
      log({ type: "provider_request", body: hooks.get("before_provider_request")?.({ payload }, { model }) ?? payload });
      if (request.message.startsWith("interact")) {
        prompt = request;
        process.stderr.write("private-fixture-token\n".repeat(16000));
        process.stdout.write("extension noise\r\n");
        assert.equal(request.images?.[0]?.mimeType, "image/png");
        assert.equal(thinkingLevel, "max");
        dialog("input", "input", { placeholder: "允许空字符串" });
      } else if (request.message === "handled") {
        reply(request, { disposition: "handled" });
      } else if (request.message === "reject") {
        reply(request, undefined, false);
      } else if (request.message === "crash") {
        process.exit(4);
      } else if (request.message === "oversize") {
        process.stdout.write(Buffer.alloc(16 * 1024 * 1024 + 1, 0x61));
        process.stdout.write("\n");
      } else if (request.message === "hang") {
        start(request);
        hung = true;
        const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], {
          detached: process.platform === "win32", stdio: ["ignore", "inherit", "inherit"], windowsHide: true,
        });
        child.unref();
        log({ type: "pids", ids: [process.pid, child.pid] });
        setInterval(() => {}, 1000);
        dialog("stop", "confirm");
      } else if (request.message === "steering") {
        start(request);
        event("tool_execution_start", { toolCallId: "waiting", toolName: "waitForInput" });
      } else if (request.message === "retry") {
        start(request);
        finish("第一次失败", "error", () => {
          event("auto_retry_start", { attempt: 1, maxAttempts: 2, delayMs: 100 });
          event("agent_start");
          finish("重试完成");
        });
      } else {
        start(request);
        finish(resumed ? "从原生会话恢复" : "本轮完成", request.message === "error" ? "error" : "stop");
      }
      break;
    case "steer":
      steers.push(request);
      if (steers.length === 2) {
        for (const steer of steers.toReversed()) reply(steer, { disposition: "queued" });
        for (const steer of steers) assert.equal(steer.message, "重复消息");
        finish("已收到两次转向");
      }
      break;
    case "extension_ui_response":
      if (request.id === "tool") {
        confirmTool(request.confirmed);
      } else if (request.id === "input") {
        assert.equal(request.value, "");
        dialog("confirm", "confirm", { message: "确认回答" });
      } else if (request.id === "confirm") {
        assert.equal(request.confirmed, false);
        dialog("select", "select", { options: ["甲", "乙"] });
      } else if (request.id === "select") {
        assert.equal(request.value, "乙");
        dialog("editor", "editor", { prefill: "初始文本" });
      } else if (request.id === "editor") {
        assert.equal(request.value, "第一行\n第二行");
        dialog("timeout", "input", { timeout: 120 });
      } else if (request.id === "timeout") {
        assert.equal(request.cancelled, true);
        start(prompt);
        finish("最终答复");
      } else if (request.id === "stop") {
        assert.equal(request.cancelled, true);
      }
      break;
    case "clear_queue":
      reply(request, { steering: [], followUp: [] });
      break;
    case "abort":
      if (!hung) reply(request);
      break;
    default:
      reply(request, undefined, false);
  }
});
