// Koushi for Pi (#2127): wake events become user messages, and Pi gets native
// tools to read and reply. The extension is installed once and loads into every
// Pi session, so everything below is gated on an explicit per-session opt-in.
//
// # Opt-in
//
// A session takes the subscription only when it was started with
// `--koushi-profile <id>` and a secret file (`--koushi-profile-secret-file`, or
// the path in `KOUSHI_PROFILE_SECRET_FILE`). A command-line flag is per
// process: unlike an environment variable it is not inherited by the Pi
// processes the agent itself starts, so a child session cannot take the
// profile by accident. The environment alone never opts in.
//
// # Delivery: what Pi guarantees, and what this adapter does with it
//
// `pi.sendUserMessage()` returns `void`: Pi's implementation awaits the real
// work but only reports a failure (no model, expired login, compaction in
// progress) through its own error channel, which an extension cannot observe.
// Resolving is therefore not a receipt, and this adapter does not treat it as
// one. Pi's `message_end` event for a user message fires when the message has
// entered the session transcript, whether it started a turn or was queued
// behind a running one (`deliverAs: "followUp"`). The adapter marks each
// injection with the row's cursor and acknowledges the cursor only when
// that `message_end` is seen. That is the strongest observable point, and it
// is at-least-once: a message Pi never took is redelivered, and nothing is
// acknowledged on a promise. The Claude Code adapter can only acknowledge at
// the notification write (at-most-once past it).
//
// # The start window (measured against `pi 1.4.0`)
//
// With `deliverAs: "followUp"` the call resolves while a turn is streaming (a
// call two seconds into a `-p` run wrote `sent ok`), but at `session_start`,
// while the `-p` prompt is still being processed, it throws
// `Agent is already processing. Specify streamingBehavior ('steer' or
// 'followUp') to queue the message.` Pi names its internal option
// (`streamingBehavior`), not ours, and the failure would otherwise reach only
// Pi's error log, silently dropping the row. `isNotYet` recognises exactly that
// message (also as a rejected promise). It means "not yet", never "failed":
// the injection is retried on a backoff (`RETRY_MIN_MS` doubling to
// `RETRY_MAX_MS`), or at once on the next `turn_start`/`agent_start`, and the
// row stays unacknowledged until `message_end` shows it in the transcript. A
// throw never acknowledges anything. If the session stays unready for
// `startWindowBudgetMs` (default 30 s), one diagnostic is reported, the row is
// failed (not acknowledged), and later rows get a single attempt each, so the
// subscriber's own resubscribe cadence replaces a tight loop; the first success
// re-arms the diagnostic. Any other error is a permanent failure as before.
//
// If the agent is idle and no receipt arrives within `receiptTimeoutMs` the
// injection counts as failed: the row is not acknowledged and the subscription
// restarts from the acknowledged cursor. A restarted session reads the cursors
// already in its own transcript, so a message Pi took just before a crash is
// acknowledged on redelivery rather than injected twice.

import { Type } from "typebox";

import { messageText, RequestClient, TOOL_SPECS, describeError, toPiResult } from "./tools.ts";
import { WakeSubscriber, type Status } from "./subscriber.ts";
import { connectWithProfile, defaultEndpointPath, readSecretFile } from "./transport.ts";
import { cursorsIn, keysIn, wakeText } from "./wake-text.ts";
import { PROTOCOL_VERSION, type Connector, type WakeRow } from "./wire.ts";

export const EXTENSION_VERSION = "0.1.0";
export const FLAG_PROFILE = "koushi-profile";
export const FLAG_SECRET_FILE = "koushi-profile-secret-file";
export const FLAG_ENDPOINT = "koushi-endpoint";

/** The part of Pi's `ExtensionAPI` this extension uses. Declared structurally
 * so the logic is testable without Pi; `tsc` checks the real API against it. */
export interface PiApi {
  registerFlag(name: string, options: { description?: string; type: "string" }): void;
  getFlag(name: string): boolean | string | undefined;
  registerTool(tool: any): void;
  on(type: string, handler: (event: any, ctx: any) => unknown): unknown;
  sendUserMessage(content: string, options?: { deliverAs?: "steer" | "followUp" }): void | Promise<void>;
  sendMessage(
    message: { customType: string; content: string; display: boolean; details?: unknown },
    options?: { triggerTurn?: boolean; deliverAs?: "steer" | "followUp" | "nextTurn" },
  ): void;
}

export interface PiContext {
  hasUI: boolean;
  isIdle(): boolean;
  ui: { notify(message: string, level?: "info" | "warning" | "error"): void };
  sessionManager: { getBranch(): unknown[] };
}

export interface Dependencies {
  /** Replaces the real socket connector (tests). */
  connect?: Connector;
  readSecret?: (path: string) => string;
  env?: Record<string, string | undefined>;
  /** Text of the user messages already in the session (tests). */
  transcript?: (ctx: PiContext) => string[];
  receiptTimeoutMs?: number;
  /** How long an injection that throws "Agent is already processing" is retried. */
  startWindowBudgetMs?: number;
  sleep?: (ms: number) => Promise<void>;
}

interface Receipt {
  resolve: () => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setInterval>;
}

const RETRY_MIN_MS = 100;
const RETRY_MAX_MS = 2000;

/** Pi's refusal while it is not ready to queue (the session start window). */
export function isNotYet(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error);
  return /Agent is already processing/i.test(text) && /streamingBehavior/.test(text);
}

/** The text of a Pi message's content, which is a string or a list of parts. */
function textOf(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .map((part) => (part && typeof part === "object" && (part as any).type === "text" ? String((part as any).text ?? "") : ""))
    .join("\n");
}

/** The user messages on the current branch of the session. */
function transcriptTexts(ctx: PiContext): string[] {
  try {
    return ctx.sessionManager
      .getBranch()
      .map((entry: any) => (entry?.type === "message" && entry.message?.role === "user" ? textOf(entry.message.content) : ""))
      .filter((text) => text !== "");
  } catch {
    return [];
  }
}

export function createExtension(deps: Dependencies = {}) {
  return function koushi(pi: PiApi): void {
    const env = deps.env ?? process.env;
    const receiptTimeoutMs = deps.receiptTimeoutMs ?? 30_000;
    const startWindowBudgetMs = deps.startWindowBudgetMs ?? 30_000;
    const sleepFor = deps.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));

    pi.registerFlag(FLAG_PROFILE, {
      type: "string",
      description: "Koushi agent profile id. Opts this session in to wake events and the Koushi tools.",
    });
    pi.registerFlag(FLAG_SECRET_FILE, {
      type: "string",
      description: "Path of the profile's secret file (default: $KOUSHI_PROFILE_SECRET_FILE).",
    });
    pi.registerFlag(FLAG_ENDPOINT, {
      type: "string",
      description: "Path of Koushi's endpoint.json (default: the platform location).",
    });

    let subscriber: WakeSubscriber | undefined;
    let requests: RequestClient | undefined;
    let latestCtx: PiContext | undefined;
    const receipts = new Map<string, Receipt>();
    // Bumped when a session ends, so a retry loop in flight stops.
    let generation = 0;
    // Wakes a retry waiting on its backoff (the session became ready).
    let readyNow: (() => void) | undefined;
    let stallReported = false;
    const signalReady = () => readyNow?.();

    const say = (status: Status | { kind: string; text: string }) => {
      try {
        pi.sendMessage(
          { customType: `koushi-${status.kind}`, content: status.text, display: true, details: { kind: status.kind } },
          { deliverAs: "nextTurn" },
        );
      } catch {
        // Status is best effort; the log below still has it.
      }
      try {
        latestCtx?.ui.notify(status.text, status.kind === "profile_busy" ? "warning" : "info");
      } catch {
        // No UI in print and JSON modes.
      }
    };

    const shutdown = async () => {
      generation += 1;
      signalReady();
      const running = subscriber;
      subscriber = undefined;
      await running?.stop();
      requests?.close();
      requests = undefined;
      for (const receipt of receipts.values()) {
        clearInterval(receipt.timer);
        receipt.reject(new Error("session ended"));
      }
      receipts.clear();
    };

    // A user message reaching the transcript is the receipt for its envelope.
    pi.on("message_end", (event: any) => {
      const message = event?.message;
      if (message?.role !== "user" || receipts.size === 0) return;
      for (const cursor of cursorsIn(textOf(message.content))) {
        const receipt = receipts.get(cursor);
        if (!receipt) continue;
        clearInterval(receipt.timer);
        receipts.delete(cursor);
        receipt.resolve();
      }
    });

    pi.on("turn_start", signalReady);
    pi.on("agent_start", signalReady);

    pi.on("session_start", async (_event: any, ctx: PiContext) => {
      await shutdown();
      latestCtx = ctx;
      const profileId = pi.getFlag(FLAG_PROFILE);
      if (typeof profileId !== "string" || profileId === "") return; // not opted in

      const secretPath = (pi.getFlag(FLAG_SECRET_FILE) as string | undefined) || env.KOUSHI_PROFILE_SECRET_FILE;
      if (!secretPath) {
        say({
          kind: "subscription_ended",
          text: `--${FLAG_PROFILE} needs a secret file: pass --${FLAG_SECRET_FILE} <path> or set KOUSHI_PROFILE_SECRET_FILE. This session takes no wake events.`,
        });
        return;
      }
      let secret: string;
      try {
        secret = (deps.readSecret ?? readSecretFile)(secretPath ?? "");
      } catch (error) {
        say({ kind: "subscription_ended", text: `${(error as Error).message}. This session takes no wake events.` });
        return;
      }
      const endpointPath = (pi.getFlag(FLAG_ENDPOINT) as string | undefined) || defaultEndpointPath();
      const connect: Connector =
        deps.connect ??
        (() => {
          if (!endpointPath) throw new Error("cannot locate Koushi's endpoint file; pass --" + FLAG_ENDPOINT);
          return connectWithProfile({
            endpointPath,
            profile: { id: profileId, secret },
            clientVersion: EXTENSION_VERSION,
          });
        });

      const client = new RequestClient(connect);
      requests = client;
      for (const spec of TOOL_SPECS) {
        pi.registerTool({
          name: spec.name,
          label: spec.label,
          description: spec.description,
          parameters: spec.parameters ?? Type.Object({}),
          async execute(_id: string, params: unknown) {
            try {
              return toPiResult(await client.tool(spec.remote, params));
            } catch (error) {
              throw describeError(error);
            }
          },
        });
      }

      const inject = async (row: WakeRow) => {
        const text = wakeText(row, await messageText(client, row));
        const mine = generation;
        const arm = () =>
          new Promise<void>((resolve, reject) => {
            // Idle with no receipt means Pi dropped the message (no model, no
            // login). A busy agent legitimately delays it, so only idle counts.
            const timer = setInterval(() => {
              if (receipts.get(row.cursor)?.timer === timer && (latestCtx?.isIdle() ?? true)) {
                receipts.delete(row.cursor);
                clearInterval(timer);
                reject(new Error("Pi did not take the message while idle"));
              }
            }, receiptTimeoutMs);
            receipts.set(row.cursor, { resolve, reject, timer });
          });
        const disarm = (receipt: Promise<void>) => {
          receipt.catch(() => {});
          const armed = receipts.get(row.cursor);
          if (armed) clearInterval(armed.timer);
          receipts.delete(row.cursor);
        };
        // `followUp` queues behind a running turn instead of interrupting it,
        // and starts a turn at once when the agent is idle. In the start
        // window Pi throws "Agent is already processing": retry, never ack.
        let waited = 0;
        let delay = RETRY_MIN_MS;
        for (;;) {
          const receipt = arm();
          try {
            await pi.sendUserMessage(text, { deliverAs: "followUp" });
            stallReported = false;
            return { receipt };
          } catch (error) {
            disarm(receipt);
            if (!isNotYet(error) || mine !== generation) throw error;
            // After a reported stall each row gets one attempt only.
            if (stallReported || waited >= startWindowBudgetMs) {
              if (!stallReported) {
                stallReported = true;
                say({
                  kind: "injection_stalled",
                  text: `Pi kept refusing wake messages ("${(error as Error).message}") for ${Math.round(waited / 1000)} s, so wake events are not reaching this session. They stay unacknowledged and are retried.`,
                });
              }
              throw error;
            }
            await Promise.race([sleepFor(delay), new Promise<void>((resolve) => (readyNow = resolve))]);
            readyNow = undefined;
            if (mine !== generation) throw new Error("session ended");
            waited += delay;
            delay = Math.min(delay * 2, RETRY_MAX_MS);
          }
        }
      };

      subscriber = new WakeSubscriber({
        connect,
        inject,
        notify: say,
        seen: (deps.transcript ?? transcriptTexts)(ctx).flatMap(keysIn),
        sleep: deps.sleep,
        log: (message) => console.error(`koushi: ${message}`),
      });
      subscriber.start();
    });

    pi.on("session_shutdown", async () => {
      await shutdown();
    });
  };
}

export const PROTOCOL = PROTOCOL_VERSION;
export default createExtension();
