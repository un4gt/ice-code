import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import serviceTier from "./ice-service-tier.mjs";

const PROTOCOL = "2025-06-18";
const DIRECT_TOOLS = new Set([
  "orchestrator_capabilities",
  "delegate_task",
  "task_status",
]);
const BUILTIN_TOOL_SEARCH_PATHS = new Set([
  "builtin:tool-search",
  "<builtin:tool-search>",
]);
const READ_ONLY_TOOLS = new Set(["read", "grep", "find", "ls"]);

function inputSummary(input) {
  const text = JSON.stringify(input ?? {}, null, 2);
  if (text.length <= 4000) return text;
  const hash = createHash("sha256").update(text, "utf16le").digest("hex");
  const preview = text.slice(0, 4000).replace(/[\uD800-\uDBFF]$/, "");
  return `${preview}\n… ${text.length - preview.length} more characters (sha256 ${hash})`;
}

function parseSseOrJson(body, contentType) {
  if (contentType.includes("text/event-stream")) {
    for (const line of body.split("\n")) {
      const trimmed = line.startsWith("data:") ? line.slice(5).trim() : "";
      if (!trimmed) continue;
      const parsed = JSON.parse(trimmed);
      if (
        parsed.id !== undefined ||
        parsed.result !== undefined ||
        parsed.error !== undefined
      ) {
        return parsed;
      }
    }
    throw new Error("MCP SSE response had no JSON-RPC payload.");
  }
  return JSON.parse(body);
}

function createMcpClient(endpoint, extraHeaders = {}) {
  let nextId = 1;
  let sessionId;

  const headers = () => {
    const next = {
      accept: "application/json, text/event-stream",
      "content-type": "application/json",
      "mcp-protocol-version": PROTOCOL,
      ...extraHeaders,
    };
    if (sessionId !== undefined) next["mcp-session-id"] = sessionId;
    return next;
  };

  const request = async (method, params, signal) => {
    const id = nextId++;
    const response = await fetch(endpoint, {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
      signal,
    });
    const nextSession = response.headers.get("mcp-session-id");
    if (nextSession) sessionId = nextSession;
    const body = await response.text();
    if (!response.ok) {
      throw new Error(
        `MCP ${method} failed (${response.status}): ${body.slice(0, 400)}`,
      );
    }
    if (!body) return undefined;
    const parsed = parseSseOrJson(
      body,
      response.headers.get("content-type") ?? "",
    );
    if (parsed.error) {
      throw new Error(
        parsed.error.message ?? `MCP ${method} returned an error`,
      );
    }
    return parsed.result;
  };

  const notify = async (method, params, signal) => {
    await fetch(endpoint, {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ jsonrpc: "2.0", method, params }),
      signal,
    });
  };

  return {
    async connect(signal) {
      await request(
        "initialize",
        {
          protocolVersion: PROTOCOL,
          capabilities: {},
          clientInfo: { name: "ice-pi-mcp", version: "1.0.0" },
        },
        signal,
      );
      await notify("notifications/initialized", {}, signal).catch(
        () => undefined,
      );
    },
    async listTools(signal) {
      const tools = [];
      let cursor;
      do {
        const result = await request(
          "tools/list",
          cursor === undefined ? {} : { cursor },
          signal,
        );
        tools.push(...(result?.tools ?? []));
        cursor = result?.nextCursor;
      } while (cursor);
      return tools;
    },
    async callTool(name, args, signal) {
      return request("tools/call", { name, arguments: args }, signal);
    },
  };
}

function mcpModelContent(result) {
  if (result === null || result === undefined) return [];
  if (typeof result !== "object") return [{ type: "text", text: String(result) }];
  const content = [];
  if (Array.isArray(result.content)) {
    for (const part of result.content) {
      if (part?.type === "text" && typeof part.text === "string") {
        content.push({ type: "text", text: part.text });
      } else if (
        part?.type === "image" &&
        typeof part.data === "string" &&
        typeof part.mimeType === "string"
      ) {
        content.push({
          type: "image",
          data: part.data,
          mimeType: part.mimeType,
        });
      }
    }
  }
  if (content.length === 0) {
    content.push({
      type: "text",
      text: JSON.stringify(result.structuredContent ?? result),
    });
  }
  return content;
}

function mcpScriptResult(result) {
  if (typeof result !== "object" || result === null || Array.isArray(result)) {
    return result;
  }
  const { _meta: _ignored, ...scriptResult } = result;
  return scriptResult;
}

function normalizeSchema(schema) {
  if (!schema || typeof schema !== "object") {
    return { type: "object", properties: {}, additionalProperties: true };
  }
  return {
    ...schema,
    type: schema.type ?? "object",
    ...(schema.properties === undefined ? { properties: {} } : {}),
  };
}

export default async function iceMcp(pi) {
  const raw = JSON.parse(
    await readFile(new URL("./servers.json", import.meta.url), "utf8"),
  );
  const servers =
    raw && typeof raw === "object" && "servers" in raw ? raw.servers ?? {} : raw;
  const instructions =
    typeof raw?.orchestrationInstructions === "string" &&
    raw.orchestrationInstructions.trim().length > 0
      ? raw.orchestrationInstructions.trim()
      : undefined;

  for (const [name, config] of Object.entries(servers)) {
    if (name === "ice-code") continue;
    pi.registerMcpServer(name, { ...config, exposure: "direct" });
  }

  const iceConfig = servers["ice-code"];
  const supportsExposure =
    "registerMcpServer" in pi && typeof pi.registerMcpServer === "function";
  const hasBuiltinToolSearch = () =>
    typeof pi.getAllTools === "function" &&
    pi
      .getAllTools()
      .some(
        (tool) =>
          tool.name === "tool_search" &&
          BUILTIN_TOOL_SEARCH_PATHS.has(tool.sourceInfo?.path ?? ""),
      );

  let catalog = [];
  let deferOptionalTools = supportsExposure;
  let bridgeReady = false;
  const extensionPath = fileURLToPath(import.meta.url);
  const readOnlyMcpTools = new Set();

  // The host owns the current turn's mode. Only our confirmations carry the
  // per-process prefix, so another extension's own prompts still reach the user.
  pi.on("tool_call", async (event, ctx) => {
    const name = event.toolName;
    try {
      const source = pi.getAllTools?.().find((tool) => tool.name === name)?.sourceInfo?.path;
      const builtin = source === `builtin:${name}` || source === `<builtin:${name}>`;
      if (builtin && READ_ONLY_TOOLS.has(name)) return;
      if (name === "tool_search" && BUILTIN_TOOL_SEARCH_PATHS.has(source)) return;
      if (bridgeReady && readOnlyMcpTools.has(name) && source && resolve(source) === extensionPath) return;

      // A replacement named "edit" or "write" must not inherit the built-in exemption.
      const tool = !builtin && (name === "edit" || name === "write") ? `extension/${name}` : name;
      const approved = await ctx.ui.confirm(raw.toolPrefix + tool, inputSummary(event.input), {
        signal: ctx.signal,
      });
      if (approved === true && !ctx.signal?.aborted) return;
    } catch {
      return { block: true, reason: `Could not obtain approval for ${name} from Ice Code.` };
    }
    return { block: true, reason: `${name} was declined in Ice Code.` };
  });
  serviceTier(pi);

  if (iceConfig && typeof iceConfig.url === "string") {
    const typebox = await import("typebox").catch(() => null);
    const unsafeSchema = (schema) => {
      const normalized = normalizeSchema(schema);
      if (typeof typebox?.Type?.Unsafe === "function") {
        return typebox.Type.Unsafe(normalized);
      }
      return normalized;
    };
    const isDeferred = (name) => deferOptionalTools && !DIRECT_TOOLS.has(name);
    const client = createMcpClient(iceConfig.url, iceConfig.headers ?? {});

    const registerIceTools = () => {
      for (const tool of catalog) {
        const name = tool.name;
        const toolName = `mcp__ice-code__${name}`;
        if (tool.annotations?.readOnlyHint === true) readOnlyMcpTools.add(toolName);
        pi.registerTool({
          name: toolName,
          label: name,
          description: tool.description ?? name,
          parameters: unsafeSchema(tool.inputSchema),
          ...(supportsExposure
            ? { exposure: isDeferred(name) ? "deferred" : "direct" }
            : {}),
          async execute(_toolCallId, params, signal) {
            const result = await client.callTool(name, params ?? {}, signal);
            const content = mcpModelContent(result);
            const isError =
              typeof result === "object" &&
              result !== null &&
              result.isError === true;
            if (
              isError &&
              !content.some(
                (part) => part.type === "text" && part.text.length > 0,
              )
            ) {
              content.push({
                type: "text",
                text: `MCP tool ice-code/${name} returned an error`,
              });
            }
            return {
              content,
              structuredContent: mcpScriptResult(result),
              details: { server: "ice-code", tool: name },
              ...(isError ? { isError: true } : {}),
            };
          },
        });
      }
    };

    try {
      const signal = AbortSignal.timeout(10_000);
      await client.connect(signal);
      catalog = await client.listTools(signal);
      if (typeof pi.registerTool === "function" && catalog.length > 0) {
        registerIceTools();
        bridgeReady = true;
      }
    } catch {
      bridgeReady = false;
    }

    if (!bridgeReady && supportsExposure) {
      pi.registerMcpServer("ice-code", {
        ...iceConfig,
        exposure: "deferred",
      });
    }

    const reconcileDiscovery = (ctx) => {
      if (!bridgeReady || !supportsExposure) return;
      const hasSearch = hasBuiltinToolSearch();
      if (deferOptionalTools !== hasSearch) {
        deferOptionalTools = hasSearch;
        registerIceTools();
      }
      const eagerSchemas = ctx?.model?.api === "openai-completions";
      const required = [
        ...(hasSearch ? ["tool_search"] : []),
        ...(eagerSchemas
          ? catalog.map((tool) => `mcp__ice-code__${tool.name}`)
          : []),
      ];
      if (
        required.length > 0 &&
        typeof pi.getActiveTools === "function" &&
        typeof pi.setActiveTools === "function"
      ) {
        const current = pi.getActiveTools();
        const missing = required.filter((name) => !current.includes(name));
        if (missing.length > 0) {
          pi.setActiveTools([...current, ...missing]);
        }
      }
    };

    if (typeof pi.on === "function") {
      pi.on("session_tree", (_event, ctx) => reconcileDiscovery(ctx));
      pi.on("model_select", (_event, ctx) => reconcileDiscovery(ctx));
      pi.on("session_start", (_event, ctx) => reconcileDiscovery(ctx));
    }

    if (typeof pi.on === "function") {
      pi.on("before_agent_start", (event, ctx) => {
        reconcileDiscovery(ctx);
        if (!instructions) return undefined;
        const sections = event?.systemPromptOptions?.sections;
        if (
          sections &&
          typeof sections === "object" &&
          event?.systemPromptOptions?.forceSystemPrompt === undefined
        ) {
          sections.ice_code_orchestration = instructions;
          return undefined;
        }
        return {
          systemPrompt: `${event?.systemPrompt ?? ""}\n\n${instructions}`,
        };
      });
    }
  } else if (instructions && typeof pi.on === "function") {
    pi.on("before_agent_start", (event) => {
      const sections = event?.systemPromptOptions?.sections;
      if (
        sections &&
        typeof sections === "object" &&
        event?.systemPromptOptions?.forceSystemPrompt === undefined
      ) {
        sections.ice_code_orchestration = instructions;
        return undefined;
      }
      return {
        systemPrompt: `${event?.systemPrompt ?? ""}\n\n${instructions}`,
      };
    });
  }
}
