// Wire types shared with the Koushi launcher (`crates/koushi-mcp/src/wire.rs`).
// The names and spellings below are the host's; a change there is a protocol
// change and must move `PROTOCOL_VERSION` and `package.json` `koushi.ipcProtocol`
// together (the Rust test `pi_extension.rs` and `test/package.test.ts` pin both).

/** The IPC protocol this extension speaks: a profiled connection is protocol 2. */
export const PROTOCOL_VERSION = 2;

/** Largest frame either side accepts (`MAX_FRAME_BYTES`). */
export const MAX_FRAME_BYTES = 1024 * 1024;

/** The host's closed failure vocabulary, kept as an open string so an
 * unknown code from a newer host still surfaces instead of being dropped. */
export class WireError extends Error {
  readonly code: string;
  readonly reason: string | undefined;
  constructor(code: string, message: string, reason?: string) {
    super(message);
    this.name = "WireError";
    this.code = code;
    this.reason = reason;
  }
}

export interface WireErrorBody {
  code: string;
  message: string;
  reason?: string;
}

/** A wake-feed row, as pushed. Rows carry no message body. */
export interface WakeRow {
  cursor: string;
  kind?: string;
  account_id?: string;
  room_id?: string;
  event_id?: string;
  thread_root_event_id?: string;
  sender_id?: string;
}

/** Frames the host sends outside a request/response pair. */
export type ServerFrame =
  | { type: "push"; sub: number; rows: WakeRow[]; cursor: string }
  | { type: "sub_end"; sub: number; error: WireErrorBody }
  | {
      type: "wake_budget_exceeded";
      sub: number;
      room_id: string;
      window: string;
      limit: number;
      window_ms: number;
      retry_after_ms: number;
    };

/** One live IPC connection. Calls are answered in order; push-side frames come
 * from `nextFrame`, which rejects with `koushi_unavailable` once the socket
 * is gone. */
export interface Connection {
  call(method: string, params?: unknown): Promise<unknown>;
  nextFrame(): Promise<ServerFrame>;
  close(): void;
}

export type Connector = () => Promise<Connection>;

export function wireErrorFrom(body: WireErrorBody): WireError {
  return new WireError(body.code, body.message, body.reason);
}
