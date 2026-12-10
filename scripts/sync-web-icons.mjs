import { copyFile, cp, stat } from "node:fs/promises";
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

const brandPublic = new URL("../assets/brand/public/", import.meta.url);
await cp(brandPublic, destination, { recursive: true });

// When invoked on apps/web/public before building, also replace the statically imported app icon.
const bundledAppIcon = resolve(destination, "../src/assets/t3-black-web-apple-touch-180.png");
try {
  if ((await stat(bundledAppIcon)).isFile()) {
    await copyFile(new URL("apple-touch-icon.png", brandPublic), bundledAppIcon);
  }
} catch {
  // Ignore when targeting a standalone dist/ directory without src/assets.
}
