import { readFile } from "node:fs/promises";

export default async function iceMcp(pi) {
  const servers = JSON.parse(
    await readFile(new URL("./servers.json", import.meta.url), "utf8"),
  );
  for (const [name, config] of Object.entries(servers)) {
    pi.registerMcpServer(name, { ...config, exposure: "direct" });
  }
}
