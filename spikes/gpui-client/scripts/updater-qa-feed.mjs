#!/usr/bin/env node
// Serves the local updater feed for the Windows in-app update CI row.
//
//   node updater-qa-feed.mjs --root DIR --ready FILE
//
// Binds 127.0.0.1 on an ephemeral port, writes the port to FILE once listening,
// and serves files from DIR. Tests replace DIR/latest-beta.json between phases.

import { createReadStream, existsSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { resolve, sep } from "node:path";

function option(name) {
  const at = process.argv.indexOf(name);
  const value = at === -1 ? undefined : process.argv[at + 1];
  if (!value) throw new Error(`missing ${name}`);
  return value;
}

const root = resolve(option("--root"));
const ready = resolve(option("--ready"));

const server = createServer((request, response) => {
  if (request.method !== "GET" && request.method !== "HEAD") {
    response.writeHead(405, { allow: "GET, HEAD" }).end();
    return;
  }
  let pathname;
  try {
    pathname = decodeURIComponent(new URL(request.url, "http://127.0.0.1").pathname);
  } catch {
    response.writeHead(400).end();
    return;
  }
  const file = resolve(root, `.${pathname}`);
  if (file !== root && !file.startsWith(root + sep)) {
    response.writeHead(403).end();
    return;
  }
  if (!existsSync(file) || !statSync(file).isFile()) {
    response.writeHead(404).end();
    return;
  }
  const stat = statSync(file);
  response.writeHead(200, {
    "content-type": "application/octet-stream",
    "content-length": stat.size,
    "cache-control": "no-store",
  });
  if (request.method === "HEAD") {
    response.end();
    return;
  }
  createReadStream(file).pipe(response);
});

server.on("error", (error) => {
  console.error(`updater-qa-feed: ${error.message}`);
  process.exit(1);
});

server.listen(0, "127.0.0.1", () => {
  const address = server.address();
  if (!address || typeof address === "string") {
    console.error("updater-qa-feed: no TCP address");
    process.exit(1);
  }
  writeFileSync(ready, `${address.port}\n`, "utf8");
});

for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => server.close(() => process.exit(0)));
}
