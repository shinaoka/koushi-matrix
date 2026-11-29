// Native Pi tools over the same IPC, so the agent needs no MCP configuration.
//
// Each tool forwards to the host's `tools/call` with the profile's own
// connection, which is where the profile's grants apply. Requests are not
// leased, so these work in a session that lost `profile_busy` too. Argument
// names are the launcher's (`crates/koushi-mcp/src/tools.rs`) and the host
// validates them; the schemas here only guide the model.

import { Type, type TSchema } from "typebox";

import { WireError, type Connection, type Connector } from "./wire.ts";

export interface ToolSpec {
  /** Pi-facing name. */
  name: string;
  /** The launcher tool it forwards to. */
  remote: string;
  label: string;
  description: string;
  parameters: TSchema;
}

const account = Type.String({ description: "account_id from koushi_list_accounts." });
const limit = (max: number) => Type.Optional(Type.Integer({ minimum: 1, maximum: max }));

export const TOOL_SPECS: ToolSpec[] = [
  {
    name: "koushi_list_accounts",
    remote: "list_accounts",
    label: "Koushi: accounts",
    description: "List the Matrix accounts this agent profile may use, with a stable account_id for each.",
    parameters: Type.Object({}),
  },
  {
    name: "koushi_list_rooms",
    remote: "list_rooms",
    label: "Koushi: rooms",
    description: "List the rooms and direct messages the account can see, with unread counts.",
    parameters: Type.Object({
      account_id: account,
      limit: limit(200),
      cursor: Type.Optional(Type.String({ description: "Opaque cursor from the previous page." })),
      unread_only: Type.Optional(Type.Boolean()),
    }),
  },
  {
    name: "koushi_read_room_messages",
    remote: "read_room_messages",
    label: "Koushi: read room",
    description: "Read a room's most recent messages, newest first. Pass `from` with the previous page's `next` to go back further.",
    parameters: Type.Object({
      account_id: account,
      room_id: Type.String(),
      limit: limit(100),
      from: Type.Optional(Type.String()),
    }),
  },
  {
    name: "koushi_get_message",
    remote: "get_message",
    label: "Koushi: get message",
    description: "Fetch one message by event id, with its text after the latest edit and its thread or reply relation.",
    parameters: Type.Object({ account_id: account, room_id: Type.String(), event_id: Type.String() }),
  },
  {
    name: "koushi_wait_for_mentions",
    remote: "wait_for_mentions",
    label: "Koushi: mentions",
    description:
      "Read the retained wake rows for the account, optionally waiting for new ones. Use it after a restart or a quiet period to reconcile with wake events you may have missed; pass the cursor of the last row you handled.",
    parameters: Type.Object({
      account_id: account,
      cursor: Type.Optional(Type.String()),
      timeout_ms: Type.Optional(Type.Integer({ minimum: 0, maximum: 50000 })),
      limit: limit(100),
    }),
  },
  {
    name: "koushi_send_message",
    remote: "send_message",
    label: "Koushi: send message",
    description:
      "Send a plain-text message to a room. Always pass a fresh client_request_id (a new UUID) and reuse it only when retrying the same send. Reply only when a reply is warranted; a wake of kind invite is information only. reply_to_event_id quotes a message; mentions is exactly the event's m.mentions user ids (an empty list mentions nobody).",
    parameters: Type.Object({
      account_id: account,
      room_id: Type.String(),
      body: Type.String(),
      reply_to_event_id: Type.Optional(Type.String()),
      mentions: Type.Optional(Type.Array(Type.String())),
      client_request_id: Type.String({ description: "Caller-generated UUID; reuse verbatim when retrying." }),
    }),
  },
  {
    name: "koushi_send_thread_reply",
    remote: "send_thread_reply",
    label: "Koushi: thread reply",
    description:
      "Reply inside a thread. thread_root_event_id may be the root or any message already in the thread (a wake row's thread_root attribute names it). Always pass a fresh client_request_id.",
    parameters: Type.Object({
      account_id: account,
      room_id: Type.String(),
      thread_root_event_id: Type.String(),
      body: Type.String(),
      reply_to_event_id: Type.Optional(Type.String()),
      mentions: Type.Optional(Type.Array(Type.String())),
      client_request_id: Type.String({ description: "Caller-generated UUID; reuse verbatim when retrying." }),
    }),
  },
];

/** The request path: one lazily opened connection, reopened after it drops. */
export class RequestClient {
  private readonly connect: Connector;
  private connection: Connection | undefined;

  constructor(connect: Connector) {
    this.connect = connect;
  }

  async call(method: string, params: unknown): Promise<unknown> {
    for (let attempt = 0; ; attempt++) {
      this.connection ??= await this.connect();
      try {
        return await this.connection.call(method, params);
      } catch (error) {
        if (error instanceof WireError && error.code === "koushi_unavailable" && attempt === 0) {
          // The socket went away (Koushi restarted); one fresh attempt.
          this.connection.close();
          this.connection = undefined;
          continue;
        }
        throw error;
      }
    }
  }

  /** Calls one launcher tool and returns its MCP-shaped result. */
  async tool(remote: string, args: unknown): Promise<ToolResult> {
    const result = (await this.call("tools/call", { name: remote, arguments: args })) as ToolResult;
    return result;
  }

  close(): void {
    this.connection?.close();
    this.connection = undefined;
  }
}

export interface ToolResult {
  content?: { type: string; text?: string }[];
  structuredContent?: unknown;
  isError?: boolean;
}

/** Turns an MCP-shaped result into Pi's, throwing for a failed call. */
export function toPiResult(result: ToolResult): {
  content: { type: "text"; text: string }[];
  details: unknown;
} {
  const text =
    result.content
      ?.filter((part) => part.type === "text" && typeof part.text === "string")
      .map((part) => part.text as string)
      .join("\n") ?? JSON.stringify(result.structuredContent ?? null);
  if (result.isError === true) throw new Error(text || "the Koushi tool failed");
  return { content: [{ type: "text", text }], details: result.structuredContent };
}

/** Wire failures reach the model with their stable code. */
export function describeError(error: unknown): Error {
  if (error instanceof WireError) {
    return new Error(`${error.code}${error.reason ? `/${error.reason}` : ""}: ${error.message}`);
  }
  return error instanceof Error ? error : new Error(String(error));
}

/** The text of a woken message, or `undefined` (an invite, undecryptable, slow). */
export async function messageText(
  client: RequestClient,
  row: { account_id?: string; room_id?: string; event_id?: string },
  timeoutMs = 5000,
): Promise<string | undefined> {
  if (!row.account_id || !row.room_id || !row.event_id) return undefined;
  const lookup = client
    .tool("get_message", { account_id: row.account_id, room_id: row.room_id, event_id: row.event_id })
    .then((result) => {
      if (result.isError === true) return undefined;
      const body = (result.structuredContent as { body?: unknown } | undefined)?.body;
      return typeof body === "string" ? body : undefined;
    })
    .catch(() => undefined);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<undefined>((resolve) => {
    timer = setTimeout(() => resolve(undefined), timeoutMs);
  });
  try {
    return await Promise.race([lookup, timeout]);
  } finally {
    clearTimeout(timer);
  }
}
