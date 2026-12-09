// Only the author-owned definitions execute here. Rust owns the journal, waits and
// run transitions. One invocation advances to the next durable boundary.
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { resolve, join } from "node:path";
import { readdir } from "node:fs/promises";

const chunks = [];
for await (const chunk of process.stdin) chunks.push(chunk);
const request = JSON.parse(Buffer.concat(chunks));
const { directory, workflow, input, steps = [] } = request;
const require = createRequire(join(directory, "package.json"));
const load = (name) => import(pathToFileURL(require.resolve("effect/" + name)));
const [Effect, Schema, Option, Duration, Schedule] = await Promise.all(
  ["Effect", "Schema", "Option", "Duration", "Schedule"].map(load),
);
const write = process.stdout.write.bind(process.stdout);
console.log =
  console.info =
  console.debug =
    (...args) => console.error(...args);
const definitions = [];
const seen = new Set();
const metadata = {};
const store = new Map(Object.entries(request.store ?? {}));
const writes = new Map();
let insideStep = false;
function inStep(run) {
  return Effect.sync(() => {
    if (!insideStep)
      throw Error("Use the workflow store within a journaled step");
    return run();
  });
}
function entry(key, schema) {
  const read = () =>
    store.has(key)
      ? Option.some(Schema.decodeUnknownSync(schema)(store.get(key)))
      : Option.none();
  const write = (value) => {
    if (value === undefined) store.delete(key);
    else store.set(key, Schema.encodeSync(schema)(value));
    writes.set(key, { key, value: store.get(key) });
  };
  return {
    key,
    get: inStep(read),
    set: (value) => inStep(() => write(value)),
    delete: inStep(() => write(undefined)),
    update: (change) =>
      inStep(() => {
        write(change(read()));
        return read();
      }),
  };
}
let boundary;
function suspend(event) {
  return Effect.suspend(() => {
    boundary = event;
    return Effect.die("Ice workflow checkpoint");
  });
}
function checkpoint(name, kind, options, work) {
  return Effect.suspend(() => {
    if (typeof name !== "string" || !name.trim() || seen.has(name))
      throw Error("Invalid or duplicate step name: " + name);
    seen.add(name);
    const old = steps.find((s) => s.name === name);
    if (old?.status === "completed") {
      if (kind === "wait" || kind === "ask") {
        return Effect.succeed(
          old.withdrawn
            ? Option.none()
            : Option.some(
                options.returns
                  ? Schema.decodeUnknownSync(options.returns)(old.result)
                  : old.result,
              ),
        );
      }
      return Effect.succeed(
        options.returns
          ? Schema.decodeUnknownSync(Schema.toCodecJson(options.returns))(
              old.result,
            )
          : old.result,
      );
    }
    if (kind === "step") {
      insideStep = true;
      const retry = options.retry;
      const attempt =
        retry?.times > 0
          ? Effect.retry(
              Effect.suspend(() => {
                writes.clear();
                store.clear();
                for (const [key, value] of Object.entries(request.store ?? {}))
                  store.set(key, value);
                return work;
              }),
              {
                times: retry.times,
                ...(retry.schedule ? { schedule: retry.schedule } : {}),
              },
            )
          : work;
      return Effect.flatMap(attempt, (value) =>
        suspend({
          type: "step",
          name,
          kind,
          value: Schema.encodeSync(Schema.toCodecJson(options.returns))(value),
          writes: [...writes.values()],
        }),
      );
    }
    const { returns, timeout, ...details } = options;
    if (kind === "agent" && returns) {
      const { schema, definitions } = Schema.toJsonSchemaDocument(returns);
      details.outputSchema = { ...schema, $defs: definitions };
    }
    return suspend({
      type: "waiting",
      name,
      kind,
      options: details,
      timeoutMs:
        timeout == null
          ? undefined
          : Duration.toMillis(Duration.fromInputUnsafe(timeout)),
    });
  });
}
const Ice = {
  store: {
    entry,
    transaction: (effect) => effect,
    entries: (prefix, schema) =>
      inStep(() =>
        [...store]
          .filter(([key]) => key.startsWith(prefix))
          .map(([key, value]) => ({
            key,
            value: Schema.decodeUnknownSync(schema)(value),
          })),
      ),
  },
  workflow(name, options, body) {
    const def = { name, options, body };
    definitions.push(def);
    return def;
  },
  step: (name, options, code) => checkpoint(name, "step", options, code),
  agent: (name, options) => checkpoint(name, "agent", options),
  ask: (name, options) => checkpoint(name, "ask", options),
  wait: (name, options) => checkpoint(name, "wait", options),
  sleep: (name, duration) => checkpoint(name, "sleep", { timeout: duration }),
  stop: (reason) => suspend({ type: "stopped", reason }),
  skip: (reason) => suspend({ type: "skipped", reason }),
  webhook: (name, options) => ({ kind: "webhook", name, ...options }),
  Tick: Schema.Struct({ scheduledAt: Schema.String }),
  every(interval) {
    const everyMs = Duration.toMillis(Duration.fromInputUnsafe(interval));
    if (!Number.isSafeInteger(everyMs) || everyMs < 60000)
      throw Error("Workflow intervals start at one minute");
    return {
      kind: "schedule",
      name: "every:" + everyMs,
      schedule: { type: "interval", everyMs },
    };
  },
  daily(timeOfDay, { weekdays = [] } = {}) {
    const days = [...new Set(weekdays)].sort();
    if (
      !/^([01]\d|2[0-3]):[0-5]\d$/.test(timeOfDay) ||
      days.some((d) => !Number.isInteger(d) || d < 0 || d > 6)
    )
      throw Error("Invalid daily schedule");
    return {
      kind: "schedule",
      name: "daily:" + timeOfDay + ":" + days.join(","),
      schedule: {
        type: "fixed_time",
        timeOfDay,
        weekdays: days.length ? days : null,
      },
    };
  },
  WebhookRequest: Schema.Struct({
    method: Schema.String,
    headers: Schema.Record(Schema.String, Schema.String),
    query: Schema.String,
    body: Schema.String,
  }),
  title: (value) =>
    Effect.sync(() => {
      metadata.title = value;
    }),
  subject: (value) =>
    Effect.sync(() => {
      metadata.subject = value;
    }),
  tags: (values) =>
    Effect.sync(() => {
      metadata.tags = values;
    }),
};
Object.assign(globalThis, { Ice, T3: Ice, Effect, Schema, Option, Duration, Schedule });
for (const file of (await readdir(directory)).sort()) {
  if (/^[\w-][\w.-]*\.(?:ts|mts|mjs)$/.test(file))
    await import(pathToFileURL(resolve(directory, file)));
}
const choices = definitions
  .filter((d) => d.name === workflow)
  .sort((a, b) => b.options.version - a.options.version);
let output;
if (request.mode === "triggers") {
  const latest = new Map();
  for (const def of definitions)
    if (
      !latest.has(def.name) ||
      latest.get(def.name).options.version < def.options.version
    )
      latest.set(def.name, def);
  output = {
    triggers: [...latest.values()].flatMap((d) =>
      (d.options.triggers ?? []).map((t) => ({
        ...t,
        workflow: d.name,
        version: d.options.version,
      })),
    ),
  };
} else {
  const def =
    request.version == null
      ? choices[0]
      : choices.find((d) => d.options.version === request.version);
  if (!def) throw Error("Workflow or version not registered: " + workflow);
  const payload = Schema.decodeUnknownSync(def.options.payload)(input);
  if (request.mode === "webhook") {
    const hook = def.options.triggers?.find(
      (t) => t.kind === "webhook" && t.name === request.hook,
    );
    if (!hook) throw Error("Workflow hook is no longer defined");
    const key = hook.key?.(payload);
    if (key !== undefined && typeof key !== "string")
      throw Error("Expected a string webhook key");
    output = { version: def.options.version, key };
  } else if (request.mode === "validate")
    output = { version: def.options.version };
  else {
    try {
      const value = await Effect.runPromise(def.body(payload));
      output = {
        type: "completed",
        value: def.options.returns
          ? Schema.encodeSync(Schema.toCodecJson(def.options.returns))(value)
          : (value ?? null),
      };
    } catch (error) {
      if (!boundary) throw error;
      output = boundary;
    }
    output.metadata = metadata;
  }
}
write(JSON.stringify(output) + "\n");
