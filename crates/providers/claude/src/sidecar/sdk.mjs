import { execFile, spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { readFile, stat } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, extname, isAbsolute, join, resolve } from "node:path";
import { homedir } from "node:os";
import { promisify } from "node:util";
import { pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const SDK = "@anthropic-ai/claude-agent-sdk";
const SDK_VERSION = "0.3.321";
const require = createRequire(process.env.ICE_CLAUDE_SDK_ENTRY ?? import.meta.url);
const exec = promisify(execFile);

export class StartupError extends Error {
  constructor(kind, message, options) {
    super(message, options);
    this.kind = kind;
  }
}

const privateVariables = new Set();

const env = {
  ...process.env,
  ENABLE_CLAUDEAI_MCP_SERVERS: "false",
  CLAUDE_CODE_AUTO_CONNECT_IDE: "0",
  CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL: "1",
};
delete env.CLAUDECODE;
delete env.ICE_CLAUDE_SDK_ENTRY;
delete env.FORCE_CODE_TERMINAL;

export async function loadSdk(override, cwd, signal, sensitiveNames = []) {
  for (const name of sensitiveNames) privateVariables.add(name);
  if (typeof cwd !== "string" || !isAbsolute(cwd)) {
    throw new StartupError("initialization", "Claude requires an absolute working directory");
  }
  let entry;
  try {
    entry = require.resolve(SDK);
  } catch (cause) {
    throw new StartupError("missing", `Claude sidecar requires ${SDK} ${SDK_VERSION}`, { cause });
  }
  const metadata = JSON.parse(await readFile(join(dirname(entry), "package.json"), "utf8"));
  if (metadata.version !== SDK_VERSION) {
    throw new StartupError("incompatible", `Expected Claude Agent SDK ${SDK_VERSION}, got ${metadata.version}`);
  }
  const cli = override;
  if (typeof cli !== "string" || !isAbsolute(cli)) {
    throw new StartupError("missing", "Claude requires a CLI from the runtime environment");
  }
  if (!(await stat(cli).catch(() => null))?.isFile()) {
    throw new StartupError("missing", `Claude executable not found at ${cli}`);
  }
  if (process.platform === "win32" && /\.(cmd|bat|ps1)$/i.test(extname(cli))) {
    throw new StartupError("incompatible", "Set claude_path to the native Claude .exe or its Node script");
  }
  const script = /\.(mjs|cjs|js)$/i.test(extname(cli));
  async function invoke(args) {
    try {
      return await exec(script ? process.execPath : cli, script ? [cli, ...args] : args, {
        cwd, env, signal, windowsHide: true, maxBuffer: 128 * 1024, timeout: 8_000,
      });
    } catch (error) {
      if (typeof error.code === "number" && typeof error.stdout === "string") {
        return { stdout: error.stdout, stderr: error.stderr, code: error.code };
      }
      throw new StartupError("initialization", `Could not run Claude executable at ${cli}: ${diagnostic(error)}`, {
        cause: error,
      });
    }
  }
  const version = await invoke(["--version"]);
  const cliVersion = version.code === undefined && version.stdout.match(/\b\d+\.\d+\.\d+\b/)?.[0];
  if (!cliVersion) {
    throw new StartupError("incompatible", `Could not read the Claude CLI version from ${cli}`);
  }
  const api = await import(pathToFileURL(entry).href);
  return { api, cli, cliVersion, cwd, script, invoke, sdkVersion: SDK_VERSION };
}

// Older CLIs report skills alongside commands. Resolve only names the running CLI
// advertises so disabled plugins or a different workspace cannot leak into the menu.
async function skillMetadata(cwd, name) {
  if (!/^[\w.-]+$/u.test(name) || name === "." || name === "..") return;
  for (const root of [join(cwd, ".claude"), process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude")]) {
    const path = join(root, "skills", name, "SKILL.md");
    const source = await readFile(path, "utf8").catch(() => undefined);
    if (source === undefined) continue;
    const header = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/u.exec(source)?.[1] ?? "";
    return {
      path,
      userInvocable: !/^user-invocable:[ \t]*["']?false["']?[ \t]*(?:#.*)?\r?$/imu.test(header),
      userInvocationOnly: /^disable-model-invocation:[ \t]*["']?true["']?[ \t]*(?:#.*)?\r?$/imu.test(header),
    };
  }
}

function readSettingsSourceSync(spec, cwd) {
  if (typeof spec !== "string") return undefined;
  const trimmed = spec.trim();
  if (!trimmed) return undefined;
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed);
      return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : undefined;
    } catch {
      return undefined;
    }
  }
  const expanded =
    trimmed === "~"
      ? homedir()
      : trimmed.startsWith("~/") || trimmed.startsWith("~\\")
        ? join(homedir(), trimmed.slice(2))
        : trimmed;
  const path = isAbsolute(expanded) ? expanded : resolve(cwd, expanded);
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : undefined;
  } catch {
    return undefined;
  }
}

function extractLaunchSettings(launchArgs, cwd) {
  const args = Array.isArray(launchArgs) ? launchArgs : [];
  const remainingArgs = [];
  let settings;
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    let spec;
    if (arg === "--settings" && i + 1 < args.length) {
      spec = args[++i];
    } else if (typeof arg === "string" && arg.startsWith("--settings=")) {
      spec = arg.slice("--settings=".length);
    } else {
      remainingArgs.push(arg);
      continue;
    }
    const parsed = readSettingsSourceSync(spec, cwd);
    if (parsed) {
      settings = mergeSettingsObjects(settings, parsed);
    } else {
      remainingArgs.push("--settings", spec);
    }
  }
  return { settings, remainingArgs };
}

function mergeSettingsObjects(base, overlay) {
  if (!base) return overlay ? { ...overlay } : undefined;
  if (!overlay) return { ...base };
  const merged = { ...base, ...overlay };
  if (base.env || overlay.env) {
    merged.env = { ...(base.env ?? {}), ...(overlay.env ?? {}) };
  }
  if (base.permissions || overlay.permissions) {
    const baseAsk = Array.isArray(base.permissions?.ask) ? base.permissions.ask : [];
    const overlayAsk = Array.isArray(overlay.permissions?.ask) ? overlay.permissions.ask : [];
    merged.permissions = {
      ...(base.permissions ?? {}),
      ...(overlay.permissions ?? {}),
      ...(baseAsk.length || overlayAsk.length
        ? { ask: [...new Set([...baseAsk, ...overlayAsk])] }
        : {}),
    };
  }
  return merged;
}

async function endpointFor(cwd, launchArgs) {
  const { settings: launchSettings } = extractLaunchSettings(launchArgs, cwd);
  if (typeof launchSettings?.env?.ANTHROPIC_BASE_URL === "string") {
    return launchSettings.env.ANTHROPIC_BASE_URL;
  }
  const paths = [
    join(cwd, ".claude", "settings.local.json"), join(cwd, ".claude", "settings.json"),
    join(env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude"), "settings.json"),
  ];
  for (const path of paths) {
    try {
      const settings = JSON.parse(await readFile(path, "utf8"));
      if (typeof settings?.env?.ANTHROPIC_BASE_URL === "string") return settings.env.ANTHROPIC_BASE_URL;
    } catch { /* Missing settings or a CLI-supported non-JSON format. */ }
  }
  return env.ANTHROPIC_BASE_URL;
}

export async function probe(sdk, signal) {
  const { stdout, code } = await sdk.invoke(["auth", "status", "--json"]);
  let auth;
  try {
    auth = JSON.parse(stdout);
  } catch (cause) {
    throw new StartupError("incompatible", "Claude CLI did not return JSON for auth status", { cause });
  }
  let customEndpoint = false;
  try {
    const endpoint = new URL(await endpointFor(sdk.cwd, sdk.launchArgs));
    customEndpoint = endpoint.origin !== "https://api.anthropic.com";
  } catch { /* Stock endpoint or no override. */ }
  if (!customEndpoint && auth?.loggedIn === false) {
    throw new StartupError("auth", "Claude has no configured authentication");
  }
  if (!customEndpoint && (auth?.loggedIn !== true || code !== undefined)) {
    throw new StartupError("initialization", "Claude auth status could not verify the local credential configuration");
  }

  const controller = new AbortController();
  const abort = () => controller.abort();
  signal.addEventListener("abort", abort, { once: true });
  let query;
  try {
    if (signal.aborted) controller.abort();
    query = openQuery(sdk, (async function* () {
      await untilAbort(controller.signal);
    })(), controller, { persistSession: false, tools: [], permissionMode: "dontAsk" });
    const result = await query.runtime.initializationResult();
    const refreshed = await query.runtime.reloadSkills?.().catch(() => undefined);
    const commands = result.commands ?? [];
    const skills = await Promise.all((refreshed?.skills ?? commands).map(async (entry) => {
      const metadata = await skillMetadata(sdk.cwd, entry.name);
      if (metadata || refreshed?.skills) return { ...entry, ...metadata };
    }));
    const hidden = new Set(skills.filter((skill) => skill?.userInvocable === false).map((skill) => skill.name));
    return {
      auth_label: customEndpoint ? "Custom API endpoint"
        : auth?.apiProvider === "bedrock" ? "Amazon Bedrock"
        : /api.?key/i.test(auth?.authMethod ?? "") ? "API key" : undefined,
      models: (result.models ?? []).map((model) => {
        const wire = (model.resolvedModel || model.value).replace(/\[[^\]]*\]$/, "");
        const base = wire.replace(/^(?:[a-z-]+\.)?anthropic\./, "").replace(/-v\d+(?::\d+)?$/, "").replace(/@[^@]*$/, "");
        return base === wire ? model : { ...model, backendSlug: base };
      }),
      commands: commands.filter((command) => !hidden.has(command.name)),
      skills: skills.filter((skill) => skill && !hidden.has(skill.name)),
    };
  } finally {
    signal.removeEventListener("abort", abort);
    if (query) await query.close();
    else controller.abort();
  }
}

export function openQuery(sdk, prompt, controller, options) {
  let cli;
  let exited;
  let stderr = "";
  const { settings: launchSettings, remainingArgs } = extractLaunchSettings(sdk.launchArgs, sdk.cwd);
  const mergedSettings = mergeSettingsObjects(
    launchSettings,
    {
      ...options.settings,
      ...(sdk.autoCompactWindow ? {
        autoCompactWindow: sdk.autoCompactWindow,
        env: { ...options.settings?.env, CLAUDE_CODE_AUTO_COMPACT_WINDOW: String(sdk.autoCompactWindow) },
      } : {}),
      disableAllHooks: true,
    },
  );
  const runtime = sdk.api.query({
    prompt,
    options: {
      ...options,
      cwd: sdk.cwd,
      abortController: controller,
      pathToClaudeCodeExecutable: sdk.cli,
      settingSources: ["user", "project", "local"],
      strictMcpConfig: true,
      mcpServers: options.mcpServers ?? {},
      env: sdk.pinnedAliases?.includes(options.model)
        ? {...env, [`ANTHROPIC_DEFAULT_${options.model.toUpperCase()}_MODEL`]:options.model} : env,
      settings: mergedSettings,
      stderr(data) {
        stderr = (stderr + data).slice(-8_192);
      },
      spawnClaudeCodeProcess({ command, args, cwd, env: childEnv, signal }) {
        const index = sdk.script ? Math.max(0, args.indexOf(sdk.cli) + 1) : 0;
        const launch = [...args.slice(0, index), ...remainingArgs, ...args.slice(index)];
        cli = spawn(sdk.script ? process.execPath : command, launch, {
          cwd, env: childEnv, signal, windowsHide: true, stdio: ["pipe", "pipe", "pipe"],
        });
        exited = new Promise((resolve) => cli.once("close", () => resolve(true)));
        return cli;
      },
    },
  });
  return {
    runtime,
    detail: (error) => queryFailure(error, stderr),
    async close() {
      try {
        runtime.close();
      } finally {
        controller.abort();
      }
      if (exited && !(await Promise.race([exited, delay(700, false, { ref: false })]))) {
        cli.kill("SIGKILL");
        if (!(await Promise.race([exited, delay(700, false, { ref: false })]))) {
          throw new Error("Claude CLI did not exit after termination");
        }
      }
    },
  };
}

export function untilAbort(signal) {
  return new Promise((resolve) => {
    if (signal.aborted) resolve();
    else signal.addEventListener("abort", resolve, { once: true });
  });
}

export function diagnostic(error) {
  let message = String(error?.message ?? error);
  for (const key of [
    ...privateVariables,
    "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN",
    "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "ANTHROPIC_FOUNDRY_API_KEY",
  ]) {
    if (env[key]) message = message.replaceAll(env[key], "[redacted]");
  }
  return Buffer.from(message.slice(-8_192), "utf8").toString("utf8").trim();
}

function queryFailure(error, stderr) {
  const message = String(error?.message ?? error);
  const details = message + "\n" + stderr;
  if (/no conversation found|session (?:file )?not found/i.test(details)) {
    return "Claude could not find the session transcript in the configured session store";
  }
  if (/not logged in|invalid api key|authentication failed/i.test(details)) {
    return "Claude could not authenticate with the configured credentials";
  }
  if (/unknown option|unknown argument/i.test(details)) {
    return "Claude CLI rejected the launch options for this Claude Agent SDK version";
  }
  return diagnostic(message);
}
