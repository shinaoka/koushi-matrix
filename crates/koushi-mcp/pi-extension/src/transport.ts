// The real local-socket connection (Unix socket, or a Windows named pipe).
//
// Mirrors the launcher's client (`crates/koushi-mcp/src/ipc.rs`): endpoint.json
// is re-read on every connect so a Koushi restart with a fresh token needs no
// session restart, the token is never sent to a socket another user could own,
// and the profile secret is read from a 0600 file, never from argv.

import { closeSync, constants, fstatSync, lstatSync, openSync, readFileSync } from "node:fs";
import net from "node:net";
import { homedir } from "node:os";
import { join, dirname, isAbsolute } from "node:path";
import { env as processEnv } from "node:process";

import {
  MAX_FRAME_BYTES,
  PROTOCOL_VERSION,
  WireError,
  wireErrorFrom,
  type Connection,
  type ServerFrame,
  type WireErrorBody,
} from "./wire.ts";

/** The directory name the desktop app uses for its data (`DATA_DIR_NAME`). */
export const DATA_DIR_NAME = "koushi-desktop";
/** Covers the host's 50 s maximum long poll plus settlement overhead. */
const CALL_TIMEOUT_MS = 70_000;
const CONNECT_TIMEOUT_MS = 2_000;
const HANDSHAKE_TIMEOUT_MS = 10_000;

export interface ProfileCredentials {
  id: string;
  secret: string;
}

export function defaultEndpointPath(
  platform: NodeJS.Platform = process.platform,
  env: NodeJS.ProcessEnv = processEnv,
): string | undefined {
  if (platform === "darwin") {
    return join(homedir(), "Library/Application Support", DATA_DIR_NAME, "mcp/endpoint.json");
  }
  if (platform === "win32") {
    return env.LOCALAPPDATA ? join(env.LOCALAPPDATA, DATA_DIR_NAME, "mcp", "endpoint.json") : undefined;
  }
  const base = env.XDG_DATA_HOME || join(homedir(), ".local/share");
  return join(base, DATA_DIR_NAME, "mcp/endpoint.json");
}

const isWindows = process.platform === "win32";
const unavailable = () => new WireError("koushi_unavailable", "koushi_unavailable");

/** Opens a private regular file without following a symlink, or throws. */
function readPrivateFile(path: string, maxBytes: number): string {
  const flags = constants.O_RDONLY | (isWindows ? 0 : constants.O_NOFOLLOW);
  const fd = openSync(path, flags);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) throw new Error("not a regular file");
    if (!isWindows) {
      if (stat.uid !== process.geteuid?.() || (stat.mode & 0o077) !== 0) {
        throw new Error("file must be owned by you and mode 0600");
      }
    }
    if (stat.size > maxBytes) throw new Error("file too large");
    return readFileSync(fd, "utf8");
  } finally {
    closeSync(fd);
  }
}

/** Reads a profile secret file; the error text never contains the path or content. */
export function readSecretFile(path: string): string {
  let text: string;
  try {
    text = readPrivateFile(path, 4096);
  } catch (error) {
    throw new Error(`cannot use the profile secret file: ${(error as Error).message}`);
  }
  const secret = text.trim();
  if (secret === "") throw new Error("cannot use the profile secret file: it is empty");
  return secret;
}

interface EndpointFile {
  schema: number;
  endpoint: string;
  token: string;
}

function readEndpoint(path: string): EndpointFile {
  try {
    if (!isWindows) {
      const parent = lstatSync(dirname(path));
      if (parent.uid !== process.geteuid?.() || (parent.mode & 0o077) !== 0) throw new Error("untrusted");
    }
    const parsed = JSON.parse(readPrivateFile(path, 16 * 1024)) as EndpointFile;
    const local = isWindows ? /^\\\\\.\\pipe\\[^\\/]+$/.test(parsed.endpoint) : isAbsolute(parsed.endpoint);
    if (parsed.schema !== 1 || !local || !parsed.token || parsed.token.length > 1024) throw new Error("invalid");
    return parsed;
  } catch {
    throw unavailable();
  }
}

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: unknown) => void;
  timer: ReturnType<typeof setTimeout>;
}

const isPushSide = (type: unknown) =>
  type === "push" || type === "sub_end" || type === "wake_budget_exceeded";

/** One socket, one reader: every line is dispatched on arrival, so a request
 * in flight and a waiting `nextFrame` never compete for the same bytes. */
class SocketConnection implements Connection {
  private readonly socket: net.Socket;
  private buffer = "";
  private ended = false;
  private nextId = 1;
  private requests: Promise<unknown> = Promise.resolve();
  private readonly pending = new Map<number, Pending>();
  private readonly frames: ServerFrame[] = [];
  private frameWaiter: { resolve: (frame: ServerFrame) => void; reject: (error: unknown) => void } | undefined;
  /** Receives the handshake reply, which is the first line. */
  private handshake: ((message: any) => void) | undefined;

  constructor(socket: net.Socket) {
    this.socket = socket;
    socket.setEncoding("utf8");
    socket.on("data", (chunk: string) => this.onData(chunk));
    socket.on("close", () => this.onEnd());
    socket.on("error", () => this.onEnd());
  }

  private onData(chunk: string): void {
    this.buffer += chunk;
    for (let index = this.buffer.indexOf("\n"); index >= 0; index = this.buffer.indexOf("\n")) {
      const line = this.buffer.slice(0, index);
      this.buffer = this.buffer.slice(index + 1);
      this.dispatch(line);
    }
    if (Buffer.byteLength(this.buffer) > MAX_FRAME_BYTES) this.close();
  }

  private dispatch(line: string): void {
    let message: any;
    try {
      message = JSON.parse(line);
    } catch {
      this.close();
      return;
    }
    if (this.handshake) {
      const done = this.handshake;
      this.handshake = undefined;
      done(message);
    } else if (message.type === "response") {
      const waiting = this.pending.get(message.id);
      if (!waiting) return;
      this.pending.delete(message.id);
      clearTimeout(waiting.timer);
      if (message.ok) waiting.resolve(message.result ?? null);
      else waiting.reject(wireErrorFrom((message.error as WireErrorBody) ?? { code: "internal", message: "internal" }));
    } else if (isPushSide(message.type)) {
      if (this.frameWaiter) {
        const waiter = this.frameWaiter;
        this.frameWaiter = undefined;
        waiter.resolve(message as ServerFrame);
      } else {
        this.frames.push(message as ServerFrame);
      }
    } else if (message.type === "error") {
      // A fatal frame after the handshake: fail what is waiting, then close.
      const error = wireErrorFrom(message as WireErrorBody);
      for (const waiting of this.pending.values()) waiting.reject(error);
      this.pending.clear();
      this.close();
    }
  }

  private onEnd(): void {
    if (this.ended) return;
    this.ended = true;
    for (const waiting of this.pending.values()) {
      clearTimeout(waiting.timer);
      waiting.reject(unavailable());
    }
    this.pending.clear();
    this.frameWaiter?.reject(unavailable());
    this.frameWaiter = undefined;
    const handshake = this.handshake;
    this.handshake = undefined;
    handshake?.(undefined);
  }

  /** Sends the hello and waits for the host's reply line. */
  hello(message: unknown, timeoutMs: number): Promise<any> {
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.handshake = undefined;
        resolve(undefined);
      }, timeoutMs);
      this.handshake = (reply) => {
        clearTimeout(timer);
        resolve(reply);
      };
      try {
        this.write(message);
      } catch {
        clearTimeout(timer);
        this.handshake = undefined;
        resolve(undefined);
      }
    });
  }

  private write(value: unknown): void {
    const line = `${JSON.stringify(value)}\n`;
    if (Buffer.byteLength(line) > MAX_FRAME_BYTES) throw new WireError("unsupported", "request too large");
    if (this.ended) throw unavailable();
    this.socket.write(line);
  }

  call(method: string, params: unknown = {}): Promise<unknown> {
    // The host answers one request at a time, so calls are serialised here.
    const run = () =>
      new Promise<unknown>((resolve, reject) => {
        const id = this.nextId++;
        const timer = setTimeout(() => {
          this.pending.delete(id);
          reject(unavailable());
        }, CALL_TIMEOUT_MS);
        this.pending.set(id, { resolve, reject, timer });
        try {
          this.write({ type: "request", id, method, params });
        } catch (error) {
          this.pending.delete(id);
          clearTimeout(timer);
          reject(error);
        }
      });
    const result = this.requests.then(run, run);
    this.requests = result.catch(() => undefined);
    return result;
  }

  nextFrame(): Promise<ServerFrame> {
    const queued = this.frames.shift();
    if (queued) return Promise.resolve(queued);
    if (this.ended) return Promise.reject(unavailable());
    return new Promise((resolve, reject) => {
      this.frameWaiter = { resolve, reject };
    });
  }

  close(): void {
    this.onEnd();
    this.socket.destroy();
  }
}

export interface ConnectOptions {
  endpointPath: string;
  profile: ProfileCredentials;
  clientVersion: string;
  /** The client name the host shows in its settings page. */
  clientName?: string;
}

/** Connects and completes the protocol 2 hello with the profile. */
export async function connectWithProfile(options: ConnectOptions): Promise<Connection> {
  const endpoint = readEndpoint(options.endpointPath);
  const socket = await new Promise<net.Socket>((resolve, reject) => {
    const candidate = net.createConnection(endpoint.endpoint);
    const timer = setTimeout(() => {
      candidate.destroy();
      reject(unavailable());
    }, CONNECT_TIMEOUT_MS);
    candidate.once("connect", () => {
      clearTimeout(timer);
      resolve(candidate);
    });
    candidate.once("error", () => {
      clearTimeout(timer);
      reject(unavailable());
    });
  });
  const connection = new SocketConnection(socket);
  const reply = await connection.hello(
    {
      type: "hello",
      protocol: PROTOCOL_VERSION,
      token: endpoint.token,
      client: { name: options.clientName ?? "pi", version: options.clientVersion },
      profile: { id: options.profile.id, secret: options.profile.secret },
    },
    HANDSHAKE_TIMEOUT_MS,
  );
  if (reply === undefined) {
    connection.close();
    throw unavailable();
  }
  if (reply.type === "hello_ok" && reply.protocol === PROTOCOL_VERSION) return connection;
  connection.close();
  if (reply.type === "hello_ok") {
    throw new WireError("unsupported", "the running Koushi speaks an unsupported protocol", "protocol_version");
  }
  if (reply.type === "error" && reply.code === "unsupported" && reply.reason === undefined) {
    // A host from before protocol 2 answers a protocol 2 hello with a bare refusal.
    throw new WireError("unsupported", "the running Koushi is older than agent profiles need; update Koushi", "protocol_version");
  }
  if (reply.type === "error") throw wireErrorFrom(reply as WireErrorBody);
  throw new WireError("internal", "unexpected handshake reply");
}
