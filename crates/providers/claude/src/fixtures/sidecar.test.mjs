import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const sidecar = process.env.ICE_CLAUDE_TEST_SIDECAR ?? fileURLToPath(new URL("../sidecar/sidecar.mjs", import.meta.url));
const cli = fileURLToPath(new URL("./cli.mjs", import.meta.url));
const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWAQAAAAASUVORK5CYII=";

async function workspace(t) {
  const cwd = await mkdtemp(join(tmpdir(), "Ice Claude 测试 "));
  const override = join(cwd, "模拟 Claude.mjs");
  const clients = [];
  t.after(async () => {
    const closed = await Promise.allSettled(clients.map((client) => client.close()));
    await rm(cwd, { recursive: true, force: true });
    for (const result of closed) {
      if (result.status === "rejected") throw result.reason;
    }
  });
  await copyFile(cli, override);
  return {
    cwd,
    connect() {
      const host = client(cwd, override);
      clients.push(host);
      return host;
    },
  };
}

function client(cwd, override) {
  const child = spawn(process.execPath, [sidecar], {
    env: { ...process.env, CLAUDE_CONFIG_DIR: join(cwd, "test-config"), ANTHROPIC_BASE_URL: "https://api.anthropic.com" },
    cwd, windowsHide: true, stdio: ["pipe", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", (data) => { stderr = (stderr + data).slice(-8_192); });
  const exited = once(child, "close");
  const frames = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]();
  return {
    cwd,
    override,
    async close() {
      child.stdin.end();
      if (await Promise.race([exited, delay(2_000, false, { ref: false })]) === false) {
        child.kill("SIGKILL");
        await exited;
        assert.fail(`Sidecar did not shut down: ${stderr}`);
      }
    },
    send(type, fields = {}) {
      child.stdin.write(JSON.stringify({ v: 1, type, ...fields }) + "\n");
    },
    async next(timeout = 5_000) {
      let timer;
      try {
        const { done, value } = await Promise.race([
          frames.next(),
          new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`No frame: ${stderr}`)), timeout); }),
        ]);
        assert.equal(done, false, stderr);
        return JSON.parse(value);
      } finally {
        clearTimeout(timer);
      }
    },
  };
}

async function boot(host, isProbe, overrides = {}) {
  host.send("boot", { probe: isProbe, claude_path: host.override, cwd: host.cwd, ...overrides });
  assert.deepEqual(await host.next(), {
    v: 1, type: "hello", sdk_version: "0.3.321", cli_version: "2.1.321",
  });
}

function start(host, session_id, text, fields = {}) {
  const turn_id = randomUUID();
  host.send("start", {
    turn_id, session_id, text, files: [], permissions: "supervised",
    resume: false, model: "sonnet", effort: "xhigh", ...fields,
  });
  return turn_id;
}

async function finish(host, turn, status) {
  const events = [];
  while (true) {
    const event = await host.next();
    assert.equal(event.type, "event", JSON.stringify(event));
    assert.equal(event.turn_id, turn);
    if (event.event === "finished") {
      assert.equal(event.status, status, JSON.stringify(events.concat(event)));
      return events;
    }
    events.push(event);
  }
}

const jsonFile = async (cwd, name) => JSON.parse(await readFile(join(cwd, name), "utf8"));

test("only explicit background shells without a timeout get two hours and no permission override", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const turn = start(host, randomUUID(), "shell timeouts");
  await finish(host, turn, "completed");
  const updated = (input) => ({
    hookSpecificOutput: { hookEventName: "PreToolUse", updatedInput: { ...input, timeout: 7200000 } },
  });
  assert.deepEqual(await jsonFile(cwd, "fixture-decisions.json"), {
    serve: updated({ command: "serve", run_in_background: true, description: "Preview" }),
    watch: updated({ command: "watch", run_in_background: true }),
    build: {},
    test: {},
  });
});

test("steers the current Claude query with attachments and waits through a replaced result", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const turn = start(host, session, "await steer");
  const file = join(cwd, "steer.png");
  host.send("steer", { turn_id: turn, message_id: "bad", text: "missing", files: [{ path: file, image: true }] });
  let rejected = await host.next();
  if (rejected.event === "session") rejected = await host.next();
  assert.equal(rejected.event, "steer_reply");
  assert.equal(rejected.message_id, "bad");
  assert.ok(rejected.error);
  await writeFile(file, Buffer.from(png, "base64"));
  host.send("steer", { turn_id: turn, message_id: "ice-id", text: "new focus", files: [{ path: file, image: true }] });
  const events = await finish(host, turn, "completed");
  const input = await jsonFile(cwd, "fixture-prompt.json");
  assert.equal(input.session_id, session);
  assert.notEqual(input.uuid, turn);
  assert.equal(input.priority, "now");
  assert.equal(input.message.content[0].source.data, png);
  assert.equal(events.find(e => e.event === "steer_reply").error, undefined);
  assert.deepEqual(events.filter(e => e.event === "input_included").map(e => e.message_id), ["ice-id"]);
  assert.equal(events.at(-1).message.result, "received new focus");
  assert.equal(await readFile(join(cwd, "session-" + session), "utf8"), "await steer\nnew focus\n");
});

test("an older CLI can finish the replacement response without a UUID receipt", async (t) => {
  const { connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const turn = start(host, randomUUID(), "await steer");
  host.send("steer", { turn_id: turn, message_id: "legacy", text: "legacy steer", files: [] });
  const events = await finish(host, turn, "completed");
  assert.ok(!events.some(e => e.event === "input_included"));
  assert.equal(events.at(-1).message.result, "unattributed reply");
});

test("a queued or refused Claude prompt is not a receipt and Stop releases a pending steer", async (t) => {
  const { connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const turn = start(host, randomUUID(), "await steer");
  host.send("steer", { turn_id: turn, message_id: "refused", text: "refuse steer", files: [] });
  const events = await finish(host, turn, "completed");
  assert.ok(!events.some(e => e.event === "input_included"));
  const next = start(host, randomUUID(), "await steer");
  host.send("steer", { turn_id: next, message_id: "pending", text: "hold steer", files: [] });
  let event;
  do {
    event = await host.next();
    assert.notEqual(event.event, "input_included");
    assert.notEqual(event.event, "finished");
  } while (event.message?.terminal_reason !== "aborted_tools");
  host.send("interrupt", { turn_id: next });
  await finish(host, next, "interrupted");
});

test("returns the chosen resume action to the SDK and skips the question when disabled", async (t) => {
  const { cwd, connect } = await workspace(t);
  for (const mode of ["onReturn", "off"]) {
    const host = connect();
    await boot(host, false, { idle_compaction: mode });
    const turn = start(host, randomUUID(), "resume dialog");
    if (mode === "onReturn") {
      let event;
      do {
        event = await host.next();
        assert.equal(event.type, "event");
        assert.notEqual(event.event, "finished");
      } while (event.event !== "questions");
      const [question] = event.questions;
      assert.match(question.question, /185,000/);
      host.send("respond", { turn_id: turn, id: event.id, approved: true,
        answers: { [question.id]: { answers: ["Compact"] } } });
    }
    await finish(host, turn, "completed");
    assert.deepEqual(await jsonFile(cwd, "fixture-dialog.json"), {
      behavior: "completed", result: mode === "onReturn" ? "compact" : "continue",
    });
  }
});

test("probes the SDK without delivering a prompt and reports missing local auth", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, true);
  const frame = await host.next();
  assert.equal(frame.type, "models");
  assert.equal(frame.commands[0].name, "review");
  assert.equal(frame.skills[0].name, "review");
  assert.deepEqual(frame.models[0].supportedEffortLevels, ["high", "xhigh"]);
  const args = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(args.includes("--no-session-persistence"));
  assert.ok(args.includes("--strict-mcp-config"));
  await assert.rejects(readFile(join(cwd, "fixture-prompt.json")), { code: "ENOENT" });

  await writeFile(join(cwd, "unauthenticated"), "");
  const second = connect();
  await boot(second, true);
  assert.equal((await second.next()).kind, "auth");
});

test("hides agent-only workspace skills from both user menus", async (t) => {
  const { cwd, connect } = await workspace(t);
  const directory = join(cwd, ".claude", "skills", "review");
  await mkdir(directory, { recursive: true });
  await writeFile(join(directory, "SKILL.md"), "---\nuser-invocable: false\n---\nPrivate agent skill.");
  const host = connect();
  await boot(host, true);
  const inventory = await host.next();
  assert.deepEqual(inventory.commands, []);
  assert.deepEqual(inventory.skills, []);
});

test("dispatches an inline skill once and preserves surrounding text", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const turn = start(host, randomUUID(), "Please $review today's changes");
  await finish(host, turn, "completed");
  const prompt = await jsonFile(cwd, "fixture-prompt.json");
  assert.deepEqual(prompt.message.content, [
    { type: "text", text: "Please /review today's changes" },
    { type: "text", text: "/review today's changes" },
  ]);
});

test("resumes an external CLI session by UUID without resending its history", async (t) => {
  const { cwd, connect } = await workspace(t);
  const session = randomUUID();
  const transcript = join(cwd, `session-${session}`);
  await writeFile(transcript, "external\n");
  const host = connect();
  await boot(host, false);
  const turn = start(host, session, "next", { resume: true });
  const events = await finish(host, turn, "completed");

  const args = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(args.includes(`--resume=${session}`));
  const prompt = await jsonFile(cwd, "fixture-prompt.json");
  assert.deepEqual(prompt.message.content, [{ type: "text", text: "next" }]);
  assert.ok(events.some(event => event.message?.result === "external / next"));
  assert.equal(await readFile(transcript, "utf8"), "external\nnext\n");
});

test("streams attachments and maps SDK approvals, answers, interrupt and resume", async (t) => {
  const { cwd, connect } = await workspace(t);
  const picture = join(cwd, "图像.png");
  const file = join(cwd, "报告 文本.txt");
  await writeFile(picture, Buffer.from(png, "base64"));
  await writeFile(file, "ordinary file");
  const host = connect();
  await boot(host, false);

  const session = randomUUID();
  const first = start(host, session, "image", { files: [{ path: picture, image: true }, { path: file, image: false }] });
  const firstEvents = await finish(host, first, "completed");
  const result = firstEvents.find(event => event.message?.type === "result");
  assert.deepEqual(result.message.iceContextUsage, {
    totalTokens: 2450, maxTokens: 200000, autoCompactThreshold: 167000,
  });
  const prompt = await jsonFile(cwd, "fixture-prompt.json");
  assert.equal(prompt.uuid, first);
  assert.deepEqual(prompt.message.content[0], {
    type: "image", source: { type: "base64", media_type: "image/png", data: png },
  });
  assert.ok(prompt.message.content[1].text.includes(JSON.stringify(file)));
  const args = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(args.includes("--model=sonnet"));
  assert.ok(args.includes("--effort=xhigh"));
  assert.ok(args.includes("--permission-mode=default"));
  assert.ok(!args.includes("--allow-dangerously-skip-permissions"));
  const settingArg = args.find((arg) => arg.startsWith("--settings="));
  const settings = JSON.parse(settingArg ? settingArg.slice("--settings=".length) : args[args.indexOf("--settings") + 1]);
  assert.ok(settings.permissions.ask.includes("Bash"));
  assert.ok(settings.permissions.ask.includes("Write"));

  const resumed = start(host, session, "interact", { resume: true });
  assert.equal((await host.next()).event, "session");
  const approval = await host.next();
  const question = await host.next();
  assert.equal(approval.event, "approval");
  assert.equal(question.event, "questions");
  host.send("respond", { turn_id: resumed, id: question.id, approved: true, answers: { "0": { answers: ["A", "B"] } } });
  host.send("respond", { turn_id: resumed, id: approval.id, approved: false });
  await finish(host, resumed, "completed");
  const decisions = await jsonFile(cwd, "fixture-decisions.json");
  assert.equal(decisions.approve.behavior, "deny");
  assert.deepEqual(decisions.question.updatedInput.answers, { "Choose options": "A, B" });

  const stopped = start(host, session, "interrupt", { resume: true });
  assert.equal((await host.next()).event, "session");
  assert.equal((await host.next()).event, "approval");
  assert.equal((await host.next()).event, "questions");
  host.send("interrupt", { turn_id: stopped });
  const events = await finish(host, stopped, "interrupted");
  assert.equal(events.filter((event) => event.event === "resolved").length, 2);

  const recovered = start(host, session, "after stop", { resume: true });
  const recovery = await finish(host, recovered, "completed");
  assert.ok(recovery.some((event) => event.message?.result.includes("after stop")));
  const resumeArgs = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(resumeArgs.includes(`--resume=${session}`));

  const badImage = start(host, session, "", { resume: true, files: [{ path: file, image: true }] });
  await finish(host, badImage, "failed");
});

test("only full access enables bypass and a plan requires approval to enter its selected mode", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const plan = start(host, session, "plan", { plan: true, permissions: "accept_edits" });
  assert.equal((await host.next()).event, "session");
  const approval = await host.next();
  assert.equal(approval.event, "approval");
  assert.equal(approval.tool, "ExitPlanMode");
  host.send("respond", { turn_id: plan, id: approval.id, approved: true });
  await finish(host, plan, "completed");
  const decision = await jsonFile(cwd, "fixture-decisions.json");
  assert.equal(decision.plan.behavior, "allow");
  assert.deepEqual(decision.plan.updatedPermissions, [{ type: "setMode", mode: "acceptEdits", destination: "session" }]);
  const planArgs = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(planArgs.includes("--permission-mode=plan"));
  assert.ok(!planArgs.includes("--allow-dangerously-skip-permissions"));

  const full = start(host, session, "full access", { resume: true, permissions: "full_access" });
  await finish(host, full, "completed");
  const fullArgs = await jsonFile(cwd, "fixture-initialize.json");
  assert.ok(fullArgs.includes("--permission-mode=bypassPermissions"));
  assert.ok(fullArgs.includes("--allow-dangerously-skip-permissions"));
});

test("keeps the same Claude query through four background reviews and the parent's final reply", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const turn = start(host, session, "parallel review", {
    mcp_servers: { "ice-code": { type: "http", url: "http://127.0.0.1:1/mcp" } },
    system_instructions: "Existing orchestration instructions",
    output_instructions: "Existing output instructions",
  });
  const events = await finish(host, turn, "completed");
  const prompt = await jsonFile(cwd, "fixture-append.json");
  assert.match(prompt, /Existing orchestration instructions/);
  assert.match(prompt, /run_in_background:false/);
  assert.match(prompt, /Never run sleep/);
  assert.match(prompt, /delegate_task/);
  assert.match(prompt, /Existing output instructions/);
  const messages = events.map(event => event.message).filter(Boolean);
  assert.deepEqual(messages.filter(m => m.type === "result").map(m => m.result),
    ["waiting for four reviews", "two reports received", "combined review"]);
  assert.deepEqual(messages.filter(m => m.subtype === "task_notification").map(m => [m.task_id, m.status]),
    [["altitude", "completed"], ["efficiency", "failed"], ["simplification", "completed"], ["reuse", "completed"]]);
  assert.ok(!messages.some(m => m.type === "user" || m.parent_tool_use_id != null));
  assert.equal(await readFile(join(cwd, `session-${session}`), "utf8"), "parallel review\n");
});

test("an agent wait can be interrupted or explicitly released, without affecting the next turn", async (t) => {
  const { connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  for (const interrupt of [true, false]) {
    const turn = start(host, session, "wait for agent", { resume: !interrupt });
    while ((await host.next()).message?.type !== "result") {}
    if (interrupt) {
      host.send("interrupt", { turn_id: turn });
    } else {
      host.send("background", { turn_id: turn, request_id: randomUUID(),
        command: { kind: "wait", ids: ["review"], waiting: false } });
      assert.deepEqual((await host.next()).result, { matched: ["review"], unmatched: [] });
    }
    await finish(host, turn, interrupt ? "interrupted" : "completed");
  }
  const next = start(host, session, "foreground review", { resume: true });
  const events = await finish(host, next, "completed");
  assert.ok(events.some(event => event.message?.result === "done"));
  assert.ok(!events.some(event => event.message?.task_id === "old"));
});

test("a shell notification after an empty roster continues without a second prompt", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const first = start(host, session, "watch build");
  await finish(host, first, "completed");
  assert.deepEqual(await host.next(), { v: 1, type: "event", turn_id: first, event: "background_wake" });
  const second = randomUUID();
  host.send("continue_wake", { previous_turn_id: first, turn_id: second });
  const events = await finish(host, second, "completed");
  assert.deepEqual(events.filter(e => e.message).map(e => e.message.result), ["build done"]);
  assert.equal(await readFile(join(cwd, "session-" + session), "utf8"), "watch build\n");
});

test("a pending notification cannot complete a concurrently submitted user prompt", async (t) => {
  const { connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const first = start(host, session, "watch build");
  await finish(host, first, "completed");
  assert.equal((await host.next()).event, "background_wake");
  const second = start(host, session, "next prompt", { resume: true });
  const events = await finish(host, second, "completed");
  assert.deepEqual(events.filter(e => e.message).map(e => e.message.result), ["build done", "watch build / next prompt"]);
});

test("background shells retain one CLI across completed turns until the live roster empties", async (t) => {
  const { connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const session = randomUUID();
  const first = start(host, session, "start shells");
  const initial = await finish(host, first, "completed");
  const second = start(host, session, "stop watcher", { resume: true });
  const followUp = await finish(host, second, "completed");
  const pid = initial.find(e => e.message?.type === "result")?.message.result;
  assert.ok(pid);
  assert.equal(followUp.find(e => e.message?.type === "result")?.message.result, pid);
  assert.deepEqual(await host.next(35_000), { v: 1, type: "event", turn_id: second, event: "background_finished" });
  const third = start(host, session, "ordinary", { resume: true });
  await finish(host, third, "completed");
});

test("waits for named background tasks and stops only the named workflow", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, false);
  const turn = start(host, randomUUID(), "workflow controls");
  while ((await host.next()).event !== "approval") {}
  async function control(command) {
    const id = randomUUID();
    host.send("background", {turn_id:turn,request_id:id,command});
    const reply = await host.next();
    assert.equal(reply.request_id, id);
    assert.equal(reply.error, undefined);
    return reply.result;
  }
  assert.deepEqual(await control({kind:"wait",ids:["release","missing"],waiting:true}), {matched:["release"],unmatched:["missing"]});
  await control({kind:"stop_workflow",id:"release"});
  assert.equal(await jsonFile(cwd,"fixture-stopped.json"),"release");
  host.send("interrupt", {turn_id:turn});
  await finish(host, turn, "interrupted");
});

test("explicit effort overrides the settings environment for that turn only", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  const path = join(cwd, "settings.ds.json");
  const defaults = { env: { CLAUDE_CODE_EFFORT_LEVEL: "max", OTHER_SETTING: "keep" } };
  await writeFile(path, JSON.stringify(defaults));
  await boot(host, false, { launch_args: ["--settings", path], auto_compact_window: 786432 });

  const session = randomUUID();
  for (const [index, effort] of ["high", "low", null].entries()) {
    const turn = start(host, session, "ordinary", { resume: index > 0, effort });
    await finish(host, turn, "completed");
    const args = await jsonFile(cwd, "fixture-initialize.json");
    const settings = JSON.parse(args[args.indexOf("--settings") + 1]);
    assert.equal(settings.env.CLAUDE_CODE_EFFORT_LEVEL, effort ?? "max");
    assert.equal(settings.env.OTHER_SETTING, "keep");
    assert.equal(settings.env.CLAUDE_CODE_AUTO_COMPACT_WINDOW, "786432");
  }
  assert.deepEqual(await jsonFile(cwd, "settings.ds.json"), defaults);
});

test("passes instance launch arguments as argv and merges the compaction threshold with turn settings", async (t) => {
  const { cwd, connect } = await workspace(t);
  const host = connect();
  await boot(host, true, { launch_args: ["--add-dir", "folder with spaces"], auto_compact_window: 786432 });
  assert.equal((await host.next()).type, "models");
  const args = await jsonFile(cwd, "fixture-initialize.json");
  assert.equal(args[args.indexOf("--add-dir") + 1], "folder with spaces");
  const settings = JSON.parse(args[args.indexOf("--settings") + 1]);
  assert.equal(settings.autoCompactWindow, 786432);
  assert.equal(settings.env.CLAUDE_CODE_AUTO_COMPACT_WINDOW, "786432");
  assert.equal(settings.disableAllHooks, true);
});
