// A scripted stand-in for the Koushi local IPC host. It models only the parts
// of the contract the extension relies on: `subscribe` resumes after the
// acknowledged cursor, `ack` is cumulative, one subscription per profile
// (`profile_busy`), and every frame arrives in order.

import { WireError, type Connection, type ServerFrame, type WakeRow } from "../src/wire.ts";

export type Row = WakeRow;

export function row(n: number, extra: Partial<Row> = {}): Row {
  return {
    cursor: `mf1-${n}`,
    kind: "mention",
    account_id: "acct",
    room_id: "!room:example.org",
    event_id: `$event${n}`,
    sender_id: "@alice:example.org",
    ...extra,
  };
}

class FakeConnection implements Connection {
  readonly calls: { method: string; params: unknown }[] = [];
  private frames: ServerFrame[] = [];
  private waiter: ((frame: ServerFrame | WireError) => void) | undefined;
  closed = false;
  sub = 0;

  private readonly host: FakeHost;
  constructor(host: FakeHost) {
    this.host = host;
  }

  push(frame: ServerFrame): void {
    if (this.closed) return;
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = undefined;
      waiter(frame);
    } else {
      this.frames.push(frame);
    }
  }

  async call(method: string, params: unknown = {}): Promise<unknown> {
    this.calls.push({ method, params });
    if (this.closed) throw new WireError("koushi_unavailable", "closed");
    return this.host.handle(this, method, params as Record<string, unknown>);
  }

  nextFrame(): Promise<ServerFrame> {
    const queued = this.frames.shift();
    if (queued) return Promise.resolve(queued);
    if (this.closed) return Promise.reject(new WireError("koushi_unavailable", "closed"));
    return new Promise((resolve, reject) => {
      this.waiter = (frame) =>
        frame instanceof WireError ? reject(frame) : resolve(frame);
    });
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.host.release(this);
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = undefined;
      waiter(new WireError("koushi_unavailable", "closed"));
    }
  }
}

export class FakeHost {
  feed: Row[] = [];
  acked: string | undefined;
  holder: FakeConnection | undefined;
  readonly connections: FakeConnection[] = [];
  /** Errors the next `connect()` calls fail with, in order. */
  connectFailures: WireError[] = [];
  /** An error the next `subscribe` answers with. */
  subscribeFailure: WireError | undefined;
  /** Tool results by tool name. */
  toolResults = new Map<string, unknown>();

  connect = async (): Promise<Connection> => {
    const failure = this.connectFailures.shift();
    if (failure) throw failure;
    const connection = new FakeConnection(this);
    this.connections.push(connection);
    return connection;
  };

  release(connection: FakeConnection): void {
    if (this.holder === connection) this.holder = undefined;
  }

  /** The newest connection. */
  get last(): FakeConnection {
    return this.connections[this.connections.length - 1]!;
  }

  /** Appends a row and pushes it to the holder, as the host's pump does. */
  emit(...rows: Row[]): void {
    this.feed.push(...rows);
    if (this.holder) {
      this.holder.push({
        type: "push",
        sub: this.holder.sub,
        rows,
        cursor: rows[rows.length - 1]!.cursor,
      });
    }
  }

  /** Ends the stream the way the host does: SubEnd, lease released. */
  subEnd(code: string, reason?: string): void {
    const holder = this.holder!;
    this.holder = undefined;
    holder.push({
      type: "sub_end",
      sub: holder.sub,
      error: { code, message: code, reason },
    });
  }

  handle(
    connection: FakeConnection,
    method: string,
    params: Record<string, unknown>,
  ): unknown {
    if (method === "subscribe") {
      if (this.subscribeFailure) {
        const failure = this.subscribeFailure;
        this.subscribeFailure = undefined;
        throw failure;
      }
      if (this.holder && this.holder !== connection) {
        throw new WireError("profile_busy", "profile_busy");
      }
      this.holder = connection;
      connection.sub += 1;
      const after =
        params.after === "retained"
          ? -1
          : this.feed.findIndex((r) => r.cursor === (params.after ?? this.acked));
      const rows = this.feed.slice(after + 1);
      if (rows.length > 0) {
        connection.push({
          type: "push",
          sub: connection.sub,
          rows,
          cursor: rows[rows.length - 1]!.cursor,
        });
      }
      return { sub: connection.sub, start_cursor: "mf1-start", window: 64 };
    }
    if (method === "ack") {
      const cursor = params.cursor as string;
      const index = this.feed.findIndex((r) => r.cursor === cursor);
      const current = this.feed.findIndex((r) => r.cursor === this.acked);
      if (index > current) this.acked = cursor;
      return {};
    }
    if (method === "tools/call") {
      const name = (params as { name: string }).name;
      const result = this.toolResults.get(name);
      if (result instanceof WireError) throw result;
      return result ?? { content: [{ type: "text", text: "{}" }], structuredContent: {} };
    }
    throw new WireError("unsupported", method);
  }
}
