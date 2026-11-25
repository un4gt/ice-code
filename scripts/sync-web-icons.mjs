import { cp, stat } from "node:fs/promises";
import { resolve } from "node:path";

const output = process.argv[2];
if (!output || process.argv.length !== 3) {
  console.error("Usage: node scripts/sync-web-icons.mjs <web public or dist directory>");
  process.exit(2);
}

const destination = resolve(output);
if (!(await stat(destination)).isDirectory()) {
  throw new Error(`Expected a directory: ${destination}`);
}

await cp(new URL("../assets/brand/public/", import.meta.url), destination, { recursive: true });
