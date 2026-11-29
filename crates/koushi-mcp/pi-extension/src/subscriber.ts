// The wake subscription: subscribe with the profile, hand each row to the
// harness once, acknowledge it once the harness has it, and recover.
//
// # Delivery guarantee
//
// Core delivers at-least-once up to the acknowledged cursor. This adapter
// acknowledges a row only after the injector's `receipt` resolves, which for
// Pi means the message is in the session transcript (see `extension.ts`). That
// is stronger than the Claude Code adapter, which can only acknowledge once
// its notification line is written (at-most-once past that point). The one
// duplicate left is the crash window between the receipt and the `ack`; the
// extension closes most of it by seeding `seen` from the transcript.
//
// `ack` is cumulative, so a row is never acknowledged before every earlier row
// has been. Receipts are therefore chained in feed order.

import {
  WireError,
  type Connection,
  type Connector,
  type ServerFrame,
  type WakeRow,
  type WireErrorBody,
} from "./wire.ts";

export type StatusKind = "profile_busy" | "subscription_ended" | "wake_budget";
export interface Status {
  kind: StatusKind;
  text: string;
}

/** Hands a row to the harness. The outer promise resolves once the message was
 * submitted (rows are submitted strictly in order); `receipt` resolves when the
 * harness has taken it, and rejects when it did not. */
export type Injector = (row: WakeRow) => Promise<{ receipt: Promise<void> }>;

export interface SubscriberOptions {
  connect: Connector;
  inject: Injector;
  notify: (status: Status) => void | Promise<void>;
  /** Cursors and event ids already in the harness (a restarted session). */
  seen?: Iterable<string>;
  sleep?: (ms: number) => Promise<void>;
  log?: (message: string) => void;
}

const SEEN_CAPACITY = 1024;
const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 30_000;

export const PROFILE_BUSY_TEXT =
  "Another session already holds this agent profile's wake subscription, so this session " +
  "receives no wake events. Its request tools keep working. End the other session, or start " +
  "this one with a different profile.";

type Ended =
  | { next: "stop" }
  | { next: "resubscribe"; after?: "retained" };

/** Rows already handed to the harness, by cursor and by event id (a replay
 * after a generation change keeps the event id but not the cursor). Bounded:
 * the oldest keys are forgotten first. */
class Seen {
  private readonly order: string[] = [];
  private readonly set = new Set<string>();
  private static keys(row: WakeRow): string[] {
    return row.event_id ? [row.cursor, row.event_id] : [row.cursor];
  }
  /** Whether `row` is new; remembers it. */
  add(row: WakeRow): boolean {
    const keys = Seen.keys(row);
    if (keys.some((key) => this.set.has(key))) return false;
    this.addKeys(keys);
    return true;
  }
  addKeys(keys: Iterable<string>): void {
    for (const key of keys) {
      if (this.set.has(key)) continue;
      this.set.add(key);
      this.order.push(key);
      if (this.order.length > SEEN_CAPACITY) this.set.delete(this.order.shift()!);
    }
  }
  delete(row: WakeRow): void {
    for (const key of Seen.keys(row)) this.set.delete(key);
  }
}

export class WakeSubscriber {
  private readonly seen = new Seen();
  private stopped = false;
  private current: Connection | undefined;
  private running: Promise<void> | undefined;
  private wake: (() => void) | undefined;

  private readonly options: SubscriberOptions;

  constructor(options: SubscriberOptions) {
    this.options = options;
    this.seen.addKeys(options.seen ?? []);
  }

  /** Starts the loop. Calling it twice is a no-op. */
  start(): void {
    this.running ??= this.run();
  }

  async stop(): Promise<void> {
    this.stopped = true;
    this.current?.close();
    this.wake?.();
    await this.running;
  }

  private log(message: string): void {
    this.options.log?.(message);
  }

  private async sleep(ms: number): Promise<void> {
    if (this.stopped) return;
    const sleeping = (this.options.sleep ?? defaultSleep)(ms);
    await Promise.race([sleeping, new Promise<void>((resolve) => (this.wake = resolve))]);
    this.wake = undefined;
  }

  private async run(): Promise<void> {
    let after: "retained" | undefined;
    let delay = RETRY_MIN_MS;
    let announcedUnavailable = false;
    while (!this.stopped) {
      let connection: Connection;
      try {
        connection = await this.options.connect();
      } catch (error) {
        const code = error instanceof WireError ? error.code : "internal";
        // A refusal that will not heal (revoked profile, old Koushi) is not retried.
        if (code === "unauthorized" || code === "unsupported") {
          await this.notify(
            "subscription_ended",
            code === "unauthorized"
              ? "The agent profile was refused (revoked, or its secret changed), so no wake events arrive. Create or restore the profile in Koushi's settings and start the session again."
              : "This Koushi does not support agent profiles, or does not speak this extension's protocol. Update Koushi.",
          );
          return;
        }
        if (!announcedUnavailable) {
          announcedUnavailable = true;
          this.log(`cannot reach Koushi: ${code}`);
          await this.notify(
            "subscription_ended",
            "Koushi is not reachable, so no wake events arrive. The extension retries on its own; request tools report koushi_unavailable until Koushi returns.",
          );
        }
        await this.sleep(delay);
        delay = Math.min(delay * 2, RETRY_MAX_MS);
        continue;
      }
      announcedUnavailable = false;
      delay = RETRY_MIN_MS;
      this.current = connection;
      let ended: Ended;
      try {
        ended = await this.subscribed(connection, after);
      } finally {
        connection.close();
        this.current = undefined;
      }
      if (ended.next === "stop") return;
      after = ended.after;
      await this.sleep(RETRY_MIN_MS);
    }
  }

  private async notify(kind: StatusKind, text: string): Promise<void> {
    if (this.stopped) return;
    await this.options.notify({ kind, text });
  }

  private async subscribed(connection: Connection, after: "retained" | undefined): Promise<Ended> {
    let sub: number;
    try {
      const result = (await connection.call("subscribe", after ? { after } : {})) as { sub?: number };
      if (typeof result?.sub !== "number") return { next: "resubscribe" };
      sub = result.sub;
    } catch (error) {
      return this.afterSubscribeError(error);
    }

    // Receipts are chained so acknowledgements stay in feed order.
    let ackChain: Promise<void> = Promise.resolve();
    let broken = false;
    const failRow = (row: WakeRow, reason: unknown) => {
      // Not acknowledged, and later rows must not be either (ack is cumulative):
      // drop this subscription; Core redelivers from the acknowledged cursor.
      this.seen.delete(row);
      if (!broken) {
        broken = true;
        if (!this.stopped) this.log(`injection failed for ${row.cursor}: ${String(reason)}`);
        connection.close();
      }
    };
    const acknowledge = (cursor: string) =>
      connection.call("ack", { sub, cursor }).then(
        () => undefined,
        (error: unknown) => {
          this.log(`ack failed: ${error instanceof WireError ? error.code : "unknown"}`);
        },
      );

    for (;;) {
      let frame: ServerFrame;
      try {
        frame = await connection.nextFrame();
      } catch {
        // The socket dropped (Koushi restarted, or this loop closed it);
        // reconnect and resume after the acknowledged cursor.
        return this.stopped ? { next: "stop" } : { next: "resubscribe" };
      }
      if (frame.type === "push" && frame.sub === sub) {
        for (const row of frame.rows) {
          if (typeof row.cursor !== "string") continue;
          if (broken) break;
          if (this.seen.add(row)) {
            let receipt: Promise<void>;
            try {
              ({ receipt } = await this.options.inject(row));
            } catch (error) {
              failRow(row, error);
              break;
            }
            ackChain = ackChain.then(() =>
              receipt.then(
                () => (broken ? undefined : acknowledge(row.cursor)),
                (error: unknown) => failRow(row, error),
              ),
            );
          } else {
            // Already shown (redelivery): acknowledge again so the cursor moves
            // past it, in order behind earlier receipts.
            ackChain = ackChain.then(() => (broken ? undefined : acknowledge(row.cursor)));
          }
        }
      } else if (frame.type === "sub_end" && frame.sub === sub) {
        await ackChain;
        return this.ended(frame.error);
      } else if (frame.type === "wake_budget_exceeded") {
        await this.notify(
          "wake_budget",
          `Koushi is holding wake events for this profile: the ${frame.window} budget of ` +
            `${frame.limit} was reached. They are delivered in order after about ` +
            `${Math.ceil(frame.retry_after_ms / 1000)} s.`,
        );
      }
    }
  }

  private async afterSubscribeError(error: unknown): Promise<Ended> {
    if (!(error instanceof WireError)) return { next: "resubscribe" };
    switch (error.code) {
      case "profile_busy":
        this.log("profile_busy: another session holds this profile");
        await this.notify("profile_busy", PROFILE_BUSY_TEXT);
        return { next: "stop" };
      case "koushi_unavailable":
        return { next: "resubscribe" };
      case "resync_required":
        return { next: "resubscribe", after: "retained" };
      default:
        return this.ended(error);
    }
  }

  /** What the session is told, and what happens next, for a `SubEnd`. */
  private async ended(error: WireErrorBody): Promise<Ended> {
    const reason = error.reason ?? "";
    this.log(`subscription ended: ${error.code} ${reason}`);
    let text: string | undefined;
    let next: Ended;
    switch (error.code) {
      case "resync_required":
        if (reason === "expired_cursor" || reason === "generation_changed") {
          text =
            "Wake events may have been missed (the feed lost its position). Koushi resubscribes from the oldest retained row; call koushi_wait_for_mentions to reconcile.";
          next = { next: "resubscribe", after: "retained" };
        } else {
          // ack_stalled / write_stalled: nothing was lost, Core redelivers.
          next = { next: "resubscribe" };
        }
        break;
      case "unauthorized":
        text =
          "This agent profile was revoked or its secret changed, so no more wake events arrive. Create or restore the profile in Koushi's settings and start the session again.";
        next = { next: "stop" };
        break;
      case "not_permitted":
        text =
          "This agent profile may no longer read its account, so no more wake events arrive. Check its permissions in Koushi's settings.";
        next = { next: "stop" };
        break;
      case "account_unavailable":
        text =
          "The agent account is signed out, locked, or unavailable, so wake events pause. The extension retries on its own.";
        next = { next: "resubscribe" };
        break;
      default:
        text = `The wake subscription ended: ${error.code}.`;
        next = { next: "stop" };
    }
    if (text) await this.notify("subscription_ended", text);
    return next;
  }
}

const defaultSleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
