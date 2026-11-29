import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import { connectWithProfile, readSecretFile } from "../src/transport.ts";

const posix = process.platform !== "win32";

/** A one-connection host speaking the real line protocol. */
function startHost(script: (line: any, write: (value: unknown) => void) => void) {
  const dir = mkdtempSync(join(tmpdir(), "koushi-pi-"));
  chmodSync(dir, 0o700);
  const socketPath = join(dir, "s.sock");
  const received: any[] = [];
  const server = net.createServer((socket) => {
    let buffer = "";
    socket.on("data", (chunk) => {
      buffer += chunk.toString();
      for (let i = buffer.indexOf("\n"); i >= 0; i = buffer.indexOf("\n")) {
        const line = JSON.parse(buffer.slice(0, i));
        buffer = buffer.slice(i + 1);
        received.push(line);
        script(line, (value) => socket.write(`${JSON.stringify(value)}\n`));
      }
    });
  });
  const endpointPath = join(dir, "endpoint.json");
  writeFileSync(endpointPath, JSON.stringify({ schema: 1, endpoint: socketPath, token: "tok", pid: 1, app_version: "x" }));
  chmodSync(endpointPath, 0o600);
  return new Promise<{ endpointPath: string; received: any[]; close: () => void }>((resolve) =>
    server.listen(socketPath, () => resolve({ endpointPath, received, close: () => server.close() })),
  );
}

describe("socket transport", { skip: !posix }, () => {
  it("sends the protocol 2 hello with the profile and keeps push frames in order", async () => {
    const host = await startHost((line, write) => {
      if (line.type === "hello") write({ type: "hello_ok", protocol: 2, connection_id: "c", app_version: "x" });
      if (line.type === "request" && line.method === "subscribe") {
        // A push can overtake the response on the wire.
        write({ type: "push", sub: 1, rows: [{ cursor: "mf1-1" }], cursor: "mf1-1" });
        write({ type: "response", id: line.id, ok: true, result: { sub: 1 } });
        write({ type: "push", sub: 1, rows: [{ cursor: "mf1-2" }], cursor: "mf1-2" });
      }
      if (line.type === "request" && line.method === "ack") {
        write({ type: "response", id: line.id, ok: false, error: { code: "unsupported", message: "ack_ahead", reason: "ack_ahead" } });
      }
    });
    const connection = await connectWithProfile({
      endpointPath: host.endpointPath,
      profile: { id: "agent-1", secret: "s3cret" },
      clientVersion: "0.1.0",
    });
    const hello = host.received[0];
    assert.equal(hello.protocol, 2);
    assert.equal(hello.token, "tok");
    assert.deepEqual(hello.profile, { id: "agent-1", secret: "s3cret" });
    assert.equal(hello.client.name, "pi");

    assert.deepEqual(await connection.call("subscribe", {}), { sub: 1 });
    const first = await connection.nextFrame();
    const second = await connection.nextFrame();
    assert.deepEqual([first, second].map((f: any) => f.cursor), ["mf1-1", "mf1-2"]);

    await assert.rejects(connection.call("ack", { sub: 1, cursor: "mf1-9" }), (error: any) => error.code === "unsupported" && error.reason === "ack_ahead");
    connection.close();
    await assert.rejects(connection.nextFrame(), (error: any) => error.code === "koushi_unavailable");
    host.close();
  });

  it("maps a bare unsupported reply to a protocol_version refusal (host older than profiles)", async () => {
    const host = await startHost((line, write) => {
      if (line.type === "hello") write({ type: "error", code: "unsupported", message: "older" });
    });
    await assert.rejects(
      connectWithProfile({ endpointPath: host.endpointPath, profile: { id: "a", secret: "b" }, clientVersion: "0" }),
      (error: any) => error.code === "unsupported" && error.reason === "protocol_version",
    );
    host.close();
  });

  it("surfaces a rejected profile with the host's reason", async () => {
    const host = await startHost((line, write) => {
      if (line.type === "hello") write({ type: "error", code: "unauthorized", message: "no", reason: "profile_secret" });
    });
    await assert.rejects(
      connectWithProfile({ endpointPath: host.endpointPath, profile: { id: "a", secret: "b" }, clientVersion: "0" }),
      (error: any) => error.code === "unauthorized" && error.reason === "profile_secret",
    );
    host.close();
  });

  it("reports koushi_unavailable when there is no endpoint file", async () => {
    await assert.rejects(
      connectWithProfile({ endpointPath: "/nonexistent/endpoint.json", profile: { id: "a", secret: "b" }, clientVersion: "0" }),
      (error: any) => error.code === "koushi_unavailable",
    );
  });
});

describe("secret file", { skip: !posix }, () => {
  it("refuses a group-readable file without echoing its path or content", () => {
    const dir = mkdtempSync(join(tmpdir(), "koushi-pi-"));
    const path = join(dir, "secret");
    writeFileSync(path, "topsecret\n");
    chmodSync(path, 0o644);
    assert.throws(
      () => readSecretFile(path),
      (error: Error) => /0600/.test(error.message) && !error.message.includes(path) && !error.message.includes("topsecret"),
    );
  });

  it("reads and trims a private file", () => {
    const dir = mkdtempSync(join(tmpdir(), "koushi-pi-"));
    const path = join(dir, "secret");
    writeFileSync(path, "topsecret\n");
    chmodSync(path, 0o600);
    assert.equal(readSecretFile(path), "topsecret");
  });
});
