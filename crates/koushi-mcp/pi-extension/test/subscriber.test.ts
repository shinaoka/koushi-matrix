import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { WakeSubscriber, type Injector, type Status } from "../src/subscriber.ts";
import { FakeHost, row } from "./fake-host.ts";

/** Lets the pump, the ack chain and timers settle. */
const settle = async () => {
  for (let i = 0; i < 8; i++) await new Promise<void>((resolve) => setImmediate(resolve));
};

interface Harness {
  host: FakeHost;
  injected: string[];
  statuses: Status[];
  subscriber: WakeSubscriber;
  /** Resolves the receipt of the next unresolved injection. */
  receipts: { resolve: () => void; reject: (error: Error) => void }[];
}

/** `autoReceipt` models Pi taking the message into its transcript at once. */
function harness(autoReceipt = true): Harness {
  const host = new FakeHost();
  const injected: string[] = [];
  const statuses: Status[] = [];
  const receipts: Harness["receipts"] = [];
  const inject: Injector = async (wake) => {
    injected.push(wake.cursor);
    if (autoReceipt) return { receipt: Promise.resolve() };
    return {
      receipt: new Promise<void>((resolve, reject) => receipts.push({ resolve, reject })),
    };
  };
  const subscriber = new WakeSubscriber({
    connect: host.connect,
    inject,
    notify: (status) => void statuses.push(status),
    sleep: () => new Promise((resolve) => setImmediate(resolve)),
    log: () => {},
  });
  return { host, injected, statuses, subscriber, receipts };
}

describe("wake delivery", () => {
  it("injects each wake row exactly once and acknowledges it", async () => {
    const h = harness();
    h.host.feed = [row(1), row(2)];
    h.subscriber.start();
    await settle();
    h.host.emit(row(3));
    await settle();
    assert.deepEqual(h.injected, ["mf1-1", "mf1-2", "mf1-3"]);
    assert.equal(h.host.acked, "mf1-3");
    await h.subscriber.stop();
  });

  it("does not inject a row twice when the host redelivers it", async () => {
    const h = harness();
    h.host.feed = [row(1)];
    h.subscriber.start();
    await settle();
    // The host redelivers (lost ack, resync): same row pushed again.
    h.host.last.push({ type: "push", sub: 1, rows: [row(1)], cursor: "mf1-1" });
    await settle();
    assert.deepEqual(h.injected, ["mf1-1"]);
    // The redelivered row is acknowledged again so the cursor moves past it.
    assert.equal(h.host.last.calls.filter((c) => c.method === "ack").length, 2);
    await h.subscriber.stop();
  });

  it("acknowledges only after the harness took the message", async () => {
    const h = harness(false);
    h.host.feed = [row(1), row(2)];
    h.subscriber.start();
    await settle();
    assert.deepEqual(h.injected, ["mf1-1", "mf1-2"]);
    assert.equal(h.host.acked, undefined, "nothing acknowledged before a receipt");
    h.receipts[0]!.resolve();
    await settle();
    assert.equal(h.host.acked, "mf1-1");
    h.receipts[1]!.resolve();
    await settle();
    assert.equal(h.host.acked, "mf1-2");
    await h.subscriber.stop();
  });

  it("never acknowledges a later row past one whose receipt failed", async () => {
    const h = harness(false);
    h.host.feed = [row(1), row(2)];
    h.subscriber.start();
    await settle();
    h.receipts[1]!.resolve(); // row 2 arrived, row 1 did not
    await settle();
    assert.equal(h.host.acked, undefined, "ack is cumulative, so row 2 must wait for row 1");
    h.receipts[0]!.reject(new Error("no model"));
    await settle();
    assert.equal(h.host.acked, undefined);
    // The subscription restarts and row 1 is injected again; row 2 is not.
    assert.deepEqual(h.injected.slice(2), ["mf1-1"]);
    await h.subscriber.stop();
  });
});

describe("resume after reconnect", () => {
  it("resumes from the acknowledged cursor and skips what was acknowledged", async () => {
    const h = harness();
    h.host.feed = [row(1), row(2)];
    h.subscriber.start();
    await settle();
    assert.equal(h.host.acked, "mf1-2");

    h.host.last.close(); // Koushi restarted
    h.host.feed.push(row(3)); // arrived while disconnected
    await settle();

    const resubscribe = h.host.last.calls.find((c) => c.method === "subscribe");
    assert.deepEqual(resubscribe?.params, {}, "subscribe without `after` resumes after the ack");
    assert.deepEqual(h.injected, ["mf1-1", "mf1-2", "mf1-3"]);
    assert.equal(h.host.acked, "mf1-3");
    await h.subscriber.stop();
  });

  it("retries a connection Koushi refuses, with one status note", async () => {
    const h = harness();
    const { WireError } = await import("../src/wire.ts");
    h.host.connectFailures = [
      new WireError("koushi_unavailable", "down"),
      new WireError("koushi_unavailable", "down"),
    ];
    h.host.feed = [row(1)];
    h.subscriber.start();
    await settle();
    assert.deepEqual(h.injected, ["mf1-1"]);
    assert.equal(h.statuses.filter((s) => s.kind === "subscription_ended").length, 1);
    await h.subscriber.stop();
  });
});

describe("profile_busy", () => {
  it("is surfaced and the subscriber stops without injecting", async () => {
    const h = harness();
    const { WireError } = await import("../src/wire.ts");
    h.host.subscribeFailure = new WireError("profile_busy", "profile_busy");
    h.host.feed = [row(1)];
    h.subscriber.start();
    await settle();
    assert.deepEqual(h.injected, []);
    assert.equal(h.statuses.length, 1);
    assert.equal(h.statuses[0]!.kind, "profile_busy");
    assert.match(h.statuses[0]!.text, /request tools keep working/);
    assert.equal(h.host.connections.length, 1, "does not retry a held profile");
    await h.subscriber.stop();
  });
});

describe("SubEnd reasons", () => {
  async function endedWith(code: string, reason?: string) {
    const h = harness();
    h.subscriber.start();
    await settle();
    h.host.subEnd(code, reason);
    await settle();
    return h;
  }

  it("expired_cursor resubscribes from the oldest retained row and says so", async () => {
    const h = await endedWith("resync_required", "expired_cursor");
    assert.deepEqual(h.host.last.calls.at(-1)?.params, { after: "retained" });
    assert.equal(h.statuses[0]?.kind, "subscription_ended");
    assert.match(h.statuses[0]!.text, /missed/);
    await h.subscriber.stop();
  });

  it("generation_changed behaves like expired_cursor", async () => {
    const h = await endedWith("resync_required", "generation_changed");
    assert.deepEqual(h.host.last.calls.at(-1)?.params, { after: "retained" });
    await h.subscriber.stop();
  });

  for (const reason of ["ack_stalled", "write_stalled"]) {
    it(`${reason} resubscribes after the ack, silently`, async () => {
      const h = await endedWith("resync_required", reason);
      assert.deepEqual(h.host.last.calls.at(-1)?.params, {});
      assert.equal(h.host.connections.length, 2);
      assert.deepEqual(h.statuses, []);
      await h.subscriber.stop();
    });
  }

  it("account_unavailable pauses with a note and retries", async () => {
    const h = await endedWith("account_unavailable");
    assert.equal(h.statuses[0]?.kind, "subscription_ended");
    assert.equal(h.host.connections.length, 2);
    await h.subscriber.stop();
  });

  for (const code of ["unauthorized", "not_permitted"]) {
    it(`${code} stops for good with a note`, async () => {
      const h = await endedWith(code, "profile_revoked");
      assert.equal(h.statuses[0]?.kind, "subscription_ended");
      assert.equal(h.host.connections.length, 1, "no resubscribe");
      await h.subscriber.stop();
    });
  }

  it("an unknown ending stops with a note naming the code", async () => {
    const h = await endedWith("internal");
    assert.match(h.statuses[0]!.text, /internal/);
    assert.equal(h.host.connections.length, 1);
    await h.subscriber.stop();
  });

  it("tells the session once when the wake budget holds rows", async () => {
    const h = harness();
    h.subscriber.start();
    await settle();
    h.host.last.push({
      type: "wake_budget_exceeded",
      sub: 1,
      room_id: "!r",
      window: "room",
      limit: 30,
      window_ms: 600000,
      retry_after_ms: 90000,
    });
    await settle();
    assert.equal(h.statuses[0]?.kind, "wake_budget");
    assert.match(h.statuses[0]!.text, /90|2 min|budget/);
    await h.subscriber.stop();
  });
});
