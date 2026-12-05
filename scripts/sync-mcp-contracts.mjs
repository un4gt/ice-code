import { spawnSync } from "node:child_process";
import fs from "node:fs/promises";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

// Use the locked dependencies in the reference pnpm workspace.
// --list prints each comparison. --write refreshes registered contracts.
// --test checks successful server test responses against the reference result schemas.
// Intentionally deferred for future implementation: device_* (4), preview_recording_* (2), t3_feedback (1).
const root = fileURLToPath(new URL("../", import.meta.url));
const server = path.join(root, "refrence/t3code/apps/server");
const require = createRequire(path.join(server, "package.json"));
const dependency = (name) => import(pathToFileURL(require.resolve(name)).href);
const { Tool } = await dependency("effect/ai");
const Context = await dependency("effect/Context");
const source = (name) => import(pathToFileURL(path.join(server, "src/mcp", name)).href);
const { advertisedJsonSchema } = await source("advertisedJsonSchema.ts");
const directory = path.join(root, "crates/mcp/src");
const catalogPath = path.join(directory, "advertised.json");
const inputsPath = path.join(directory, "arguments.json");
const catalog = JSON.parse(await fs.readFile(catalogPath, "utf8"));
const inputs = {};
const results = {};
const missing = [];
const seen = new Set();
const flags = new Set(process.argv.slice(2));
let differences = 0;

for (const folder of await fs.readdir(path.join(server, "src/mcp/toolkits"), { withFileTypes: true })) {
  if (!folder.isDirectory()) continue;
  const exports = await source(`toolkits/${folder.name}/tools.ts`);
  for (const toolkit of Object.values(exports)) {
    for (const tool of Object.values(toolkit?.tools ?? {})) {
      const name = tool.name;
      // Several exposure-specific toolkits export the same tool.
      if (seen.has(name)) continue;
      seen.add(name);
      const label = `${folder.name}/${name}`;
      if (!Object.hasOwn(catalog, name)) {
        missing.push(label);
        continue;
      }
      const annotations = {};
      for (const [key, tag] of Object.entries({
        title: Tool.Title,
        readOnlyHint: Tool.Readonly,
        destructiveHint: Tool.Destructive,
        idempotentHint: Tool.Idempotent,
        openWorldHint: Tool.OpenWorld,
      })) {
        const option = Context.getOption(tool.annotations, tag);
        if (option._tag === "Some") annotations[key] = option.value;
      }
      const definition = { name, description: Tool.getDescription(tool), inputSchema: advertisedJsonSchema(tool), annotations };
      if (!isDeepStrictEqual(definition, catalog[name])) {
        console.log(`${label}: advertised contract differs`);
        differences++;
      } else if (flags.has("--list")) {
        console.log(`${label}: matches reference declaration`);
      }
      catalog[name] = definition;
      inputs[name] = Tool.getJsonSchema(tool);
      results[name] = Tool.getJsonSchemaFromSchema(tool.successSchema);
    }
  }
}
// The HTTP exposure middleware synthesizes tool_call outside of the toolkits.
inputs.tool_call = catalog.tool_call.inputSchema;
for (const name of Object.keys(catalog)) {
  if (!inputs[name]) throw new Error(`No reference declaration for ${name}`);
}
const ordered = Object.fromEntries(Object.keys(catalog).map((name) => [name, inputs[name]]));
if (flags.has("--write")) {
  await fs.writeFile(catalogPath, JSON.stringify(catalog, null, 2) + "\n");
  await fs.writeFile(inputsPath, JSON.stringify(ordered, null, 2) + "\n");
} else {
  if (!isDeepStrictEqual(ordered, JSON.parse(await fs.readFile(inputsPath, "utf8")))) {
    throw new Error("Input decoder schemas differ.");
  }
  if (differences) process.exitCode = 1;
}
for (const label of missing) console.log(`${label}: unavailable in Ice`);
const registered = Object.keys(results).length;
console.log(`${registered + missing.length} upstream toolkit tools, ${registered} registered, ${missing.length} unavailable. HTTP proxy tool_call is counted separately.`);
if (flags.has("--all") && missing.length) process.exitCode = 1;

if (flags.has("--test")) {
  const temp = await fs.mkdtemp(path.join(os.tmpdir(), "ice-mcp-"));
  try {
    const file = path.join(temp, "results.json");
    await fs.writeFile(file, JSON.stringify(results));
    const run = spawnSync("cargo", ["test", "-p", "ice-code-server", "--lib", "mcp::"], {
      cwd: root, env: { ...process.env, ICE_MCP_RESULT_SCHEMAS: file }, stdio: "inherit",
    });
    if (run.error) throw run.error;
    if (run.status !== 0) process.exitCode = run.status ?? 1;
  } finally {
    await fs.rm(temp, { recursive: true, force: true });
  }
}
