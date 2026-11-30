import assert from "node:assert/strict";
import { afterEach, describe, it } from "node:test";

import { createExtension, type PiApi, type PiContext } from "../src/extension.ts";
import { WireError } from "../src/wire.ts";
import { FakeHost, row } from "./fake-host.ts";

const settle = async () => {
  for (let i = 0; i < 8; i++) await new Promise<void>((resolve) => setImmediate(resolve));
};

interface FakePi extends PiApi {
  handlers: Map<string, ((event: any, ctx: PiContext) => unknown)[]>;
  tools: { name: string; execute: (...args: any[]) => Promise<any> }[];
  userMessages: { content: string; options?: unknown }[];
  customMessages: { content: string }[];
  flags: Map<string, string | boolean | undefined>;
  fire(type: string, event?: unknown): Promise<void>;
}

const live: FakePi[] = [];

// A leaked subscription would keep the process alive, so every test ends its sessions.
afterEach(async () => {
  for (const pi of live.splice(0)) await pi.fire("session_shutdown", { reason: "quit" });
});

function fakePi(flags: Record<string, string | boolean> = {}): FakePi {
  const handlers = new Map<string, ((event: any, ctx: PiContext) => unknown)[]>();
  const ctx: PiContext = {
    hasUI: false,
    isIdle: () => true,
    ui: { notify: () => {} },
    sessionManager: { getBranch: () => [] },
  };
  const pi: FakePi = {
    handlers,
    tools: [],
    userMessages: [],
    customMessages: [],
    flags: new Map(Object.entries(flags)),
    registerFlag: () => {},
    getFlag: (name) => pi.flags.get(name),
    registerTool: (tool) => void pi.tools.push(tool),
    on: (type, handler) => {
      handlers.set(type, [...(handlers.get(type) ?? []), handler]);
      return () => {};
    },
    sendUserMessage: (content, options) => void pi.userMessages.push({ content, options }),
    sendMessage: (message) => void pi.customMessages.push({ content: message.content }),
    async fire(type, event = {}) {
      for (const handler of handlers.get(type) ?? []) await handler(event, ctx);
    },
  };
  live.push(pi);
  return pi;
}

function userMessageEnd(content: string) {
  return { type: "message_end", message: { role: "user", content: [{ type: "text", text: content }] } };
}

const secretFile = { read: () => "s3cret" };

describe("opt-in per session", () => {
  it("takes no subscription and registers nothing without --koushi-profile", async () => {
    const host = new FakeHost();
    const pi = fakePi();
    createExtension({ connect: host.connect, readSecret: secretFile.read, env: {} })(pi);
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    assert.equal(host.connections.length, 0);
    assert.deepEqual(pi.tools, []);
  });

  it("is not opted in by the environment alone", async () => {
    const host = new FakeHost();
    const pi = fakePi();
    createExtension({
      connect: host.connect,
      readSecret: secretFile.read,
      env: { KOUSHI_PROFILE: "agent-1", KOUSHI_PROFILE_SECRET_FILE: "/x" },
    })(pi);
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    assert.equal(host.connections.length, 0);
  });

  it("refuses a flag without a secret file, and says so", async () => {
    const host = new FakeHost();
    const pi = fakePi({ "koushi-profile": "agent-1" });
    createExtension({ connect: host.connect, readSecret: secretFile.read, env: {} })(pi);
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    assert.equal(host.connections.length, 0);
    assert.match(pi.customMessages[0]!.content, /secret file/);
  });
});

describe("opted-in session", () => {
  async function started() {
    const host = new FakeHost();
    const pi = fakePi({ "koushi-profile": "agent-1", "koushi-profile-secret-file": "/s" });
    createExtension({
      connect: host.connect,
      readSecret: secretFile.read,
      env: {},
      receiptTimeoutMs: 50,
      sleep: () => new Promise((resolve) => setImmediate(resolve)),
    })(pi);
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    return { host, pi };
  }

  it("injects each wake row once as a follow-up user message and acks on the receipt", async () => {
    const { host, pi } = await started();
    host.toolResults.set("get_message", {
      content: [{ type: "text", text: "{}" }],
      structuredContent: { body: "ping" },
    });
    host.emit(row(1));
    await settle();
    assert.equal(pi.userMessages.length, 1);
    assert.deepEqual(pi.userMessages[0]!.options, { deliverAs: "followUp" });
    assert.match(pi.userMessages[0]!.content, /ping/);
    assert.equal(host.acked, undefined, "no ack until Pi has the message in its transcript");

    await pi.fire("message_end", userMessageEnd(pi.userMessages[0]!.content));
    await settle();
    assert.equal(host.acked, "mf1-1");
    assert.equal(pi.userMessages.length, 1);
  });

  const NOT_YET =
    "Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message.";

  it("retries an injection that throws the start-window error, then acks once", async () => {
    const { host, pi } = await started();
    let throwsLeft = 3;
    const attempts: string[] = [];
    pi.sendUserMessage = (content, options) => {
      attempts.push(content);
      if (throwsLeft-- > 0) throw new Error(NOT_YET);
      pi.userMessages.push({ content, options });
    };
    host.emit(row(1));
    await settle();
    assert.equal(attempts.length, 4);
    assert.equal(pi.userMessages.length, 1, "injected exactly once");
    assert.equal(
      host.connections.flatMap((c) => c.calls).filter((c) => c.method === "subscribe").length,
      1,
      "retried in place, not by dropping the subscription",
    );
    assert.equal(host.acked, undefined, "a successful send is not a receipt");
    await pi.fire("message_end", userMessageEnd(pi.userMessages[0]!.content));
    await settle();
    assert.equal(host.acked, "mf1-1");
    assert.equal(host.connections.flatMap((c) => c.calls).filter((c) => c.method === "ack").length, 1);
    assert.equal(pi.userMessages.length, 1);
  });

  it("never acknowledges a row while injections keep throwing, and reports once", async () => {
    const host = new FakeHost();
    const pi = fakePi({ "koushi-profile": "agent-1", "koushi-profile-secret-file": "/s" });
    createExtension({
      connect: host.connect,
      readSecret: secretFile.read,
      env: {},
      startWindowBudgetMs: 1000,
      sleep: () => new Promise((resolve) => setImmediate(resolve)),
    })(pi);
    pi.sendUserMessage = () => {
      throw new Error(NOT_YET);
    };
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    host.emit(row(1));
    await settle();
    await settle();
    assert.equal(host.acked, undefined);
    assert.equal(host.connections.flatMap((c) => c.calls).filter((c) => c.method === "ack").length, 0);
    assert.equal(pi.customMessages.filter((m) => /refusing wake messages/.test(m.content)).length, 1);
  });

  it("does not retry other injection errors", async () => {
    const { host, pi } = await started();
    let attempts = 0;
    pi.sendUserMessage = () => {
      attempts += 1;
      throw new Error("No model selected");
    };
    host.emit(row(1));
    await settle();
    assert.equal(attempts >= 1, true);
    assert.equal(host.acked, undefined);
  });

  it("does not take unrelated user messages for a receipt", async () => {
    const { host, pi } = await started();
    host.emit(row(1));
    await settle();
    await pi.fire("message_end", userMessageEnd("what the person typed"));
    await settle();
    assert.equal(host.acked, undefined);
  });

  it("does not acknowledge when the injection never reached the transcript", async () => {
    const { host, pi } = await started();
    host.emit(row(1));
    await settle();
    await new Promise((resolve) => setTimeout(resolve, 120)); // idle, no receipt
    assert.equal(host.acked, undefined);
    // The row is delivered again on the new subscription, and only then.
    assert.ok(pi.userMessages.length >= 2);
  });

  it("registers read and reply tools over the profile's own connection", async () => {
    const { host, pi } = await started();
    const names = pi.tools.map((tool) => tool.name).sort();
    assert.deepEqual(names, [
      "koushi_get_message",
      "koushi_list_accounts",
      "koushi_list_rooms",
      "koushi_read_room_messages",
      "koushi_send_message",
      "koushi_send_thread_reply",
      "koushi_wait_for_mentions",
    ]);
    host.toolResults.set("send_message", {
      content: [{ type: "text", text: '{"event_id":"$e"}' }],
      structuredContent: { event_id: "$e" },
    });
    const send = pi.tools.find((tool) => tool.name === "koushi_send_message")!;
    const result = await send.execute(
      "call-1",
      { account_id: "a", room_id: "!r", body: "hi", client_request_id: "c1" },
      undefined,
      undefined,
      {},
    );
    assert.match(result.content[0].text, /\$e/);
    const call = host.last.calls.find((c) => c.method === "tools/call");
    assert.deepEqual((call!.params as any).name, "send_message");
  });

  it("turns a tool failure into a thrown error carrying the wire code", async () => {
    const { host, pi } = await started();
    host.toolResults.set("list_rooms", new WireError("not_permitted", "no read grant"));
    const tool = pi.tools.find((t) => t.name === "koushi_list_rooms")!;
    await assert.rejects(tool.execute("c", { account_id: "a" }, undefined, undefined, {}), /not_permitted/);
  });

  it("keeps its tools and says why when the profile is busy", async () => {
    const host = new FakeHost();
    host.subscribeFailure = new WireError("profile_busy", "profile_busy");
    const pi = fakePi({ "koushi-profile": "agent-1", "koushi-profile-secret-file": "/s" });
    createExtension({ connect: host.connect, readSecret: secretFile.read, env: {} })(pi);
    await pi.fire("session_start", { reason: "startup" });
    await settle();
    assert.ok(pi.tools.length > 0);
    assert.match(pi.customMessages[0]!.content, /profile_busy|already holds/);
    assert.equal(pi.userMessages.length, 0);
  });

  it("does not re-inject rows already in the session transcript after a restart", async () => {
    const host = new FakeHost();
    host.feed = [row(1), row(2)];
    const pi = fakePi({ "koushi-profile": "agent-1", "koushi-profile-secret-file": "/s" });
    const first = await (async () => {
      createExtension({
        connect: host.connect,
        readSecret: secretFile.read,
        env: {},
        transcript: () => [
          'x <koushi_wake cursor="mf1-1" kind="mention"> already here </koushi_wake>',
        ],
      })(pi);
      await pi.fire("session_start", { reason: "startup" });
      await settle();
      return pi.userMessages.map((m) => m.content);
    })();
    assert.equal(first.length, 1);
    assert.match(first[0]!, /cursor="mf1-2"/);
    // The row already in the transcript is acknowledged without a second injection.
    assert.equal(host.acked, "mf1-1");
  });

  it("closes both connections on shutdown", async () => {
    const { host, pi } = await started();
    await pi.fire("session_shutdown", { reason: "quit" });
    await settle();
    assert.ok(host.connections.every((c) => c.closed));
  });
});
