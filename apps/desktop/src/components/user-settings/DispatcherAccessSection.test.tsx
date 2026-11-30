// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  AccountTabSummary,
  AgentAccounts,
  McpProfile,
  OwnerActionOutcome,
  OwnerSurfaceView,
  SettingsPatch
} from "../../domain/types";
import { AgentProfilesSection } from "./AgentProfilesSection";
import { AgentSenderListsSection } from "./AgentSenderListsSection";
import { DispatcherAccessSection } from "./DispatcherAccessSection";

const fixture = vi.hoisted(() => ({
  getView: vi.fn(),
  enable: vi.fn(),
  disable: vi.fn(),
  rotate: vi.fn(),
  remove: vi.fn(),
  revokeAll: vi.fn(),
  release: vi.fn(),
  preview: vi.fn(),
  apply: vi.fn()
}));
vi.mock("../../backend/runtimeEnvironment", () => ({ isTauriRuntime: () => true }));
vi.mock("../../backend/appRuntime", () => ({
  api: {
    getOwnerSurfaceView: fixture.getView,
    enableOwnerSurface: fixture.enable,
    disableOwnerSurface: fixture.disable,
    rotateOwnerCredential: fixture.rotate,
    removeOwnerCredential: fixture.remove,
    revokeDispatcherProfiles: fixture.revokeAll,
    releaseOwnerSlot: fixture.release,
    previewOwnerTemplate: fixture.preview,
    applyOwnerTemplate: fixture.apply
  },
  startSessionVerificationWindowDrag: vi.fn()
}));

const AGENT1 = "account:@agent1:example.invalid";
const AGENT2 = "account:@agent2:example.invalid";
const ROOM = "!work:example.invalid";
const SECRET = "s3cr3t-delegate-value-0001";
const NEW_SECRET = "n3w-delegate-value-0002";
const readOnly = { read: true, send: false, attachments: false, message_actions: false, draft: false };

const tab = (id: string, name: string, isAgent = false) => ({
  id,
  accountKey: id.replace("account:", ""),
  homeserver: "example.invalid",
  displayName: name,
  avatarSourceRef: null,
  avatarMxcUri: null,
  status: "ready",
  unreadCount: 0,
  isAgent
}) as AccountTabSummary;
const tabs = [tab(AGENT1, "Agent One", true), tab(AGENT2, "Agent Two", true), tab("account:@owner:example.invalid", "Owner")];

function view(overrides: Partial<OwnerSurfaceView> = {}): OwnerSurfaceView {
  return {
    state: "off",
    enabled: false,
    listening: false,
    credential_id: null,
    secret_path: null,
    socket_path: null,
    pool: [],
    templates: {},
    sender_ceiling: {},
    socket_group: null,
    socket_root: null,
    held_slots: [],
    dispatcher_profiles: 0,
    audit: { dir: null, rows: [], unreadable: false },
    candidate_slots: [
      { account_id: AGENT1, rooms: [{ room_id: ROOM, name: "Work room" }] },
      { account_id: AGENT2, rooms: [] }
    ],
    candidate_senders: ["@owner:example.invalid"],
    ...overrides
  };
}

function onView(overrides: Partial<OwnerSurfaceView> = {}): OwnerSurfaceView {
  return view({
    state: "on",
    enabled: true,
    listening: true,
    credential_id: "dlg_0011",
    secret_path: "/data/mcp/owner/delegate.secret",
    socket_path: "/data/mcp/owner/owner.sock",
    pool: [{ account_id: AGENT1, available: true, agent_account: true, scope_rooms: [ROOM], held: false }],
    templates: { worker: readOnly, advisor: readOnly },
    sender_ceiling: { worker: ["@owner:example.invalid"], advisor: [] },
    dispatcher_profiles: 2,
    audit: {
      dir: "/data/mcp/owner",
      unreadable: false,
      rows: [
        { time_ms: 1_700_000_000_000, method: "profile/create", outcome: "granted", reason: "ok", caller: "dispatcher", credential_id: "dlg_0011", peer_uid: 501 },
        { time_ms: 1_699_999_000_000, method: "profile/set_senders", outcome: "refused", reason: "sender_outside_ceiling", caller: "dispatcher", credential_id: "dlg_0011", peer_uid: 501 }
      ]
    },
    ...overrides
  });
}

const done = (next: OwnerSurfaceView, extra: Partial<OwnerActionOutcome> = {}): OwnerActionOutcome => ({
  ok: true,
  reason: null,
  secret: null,
  count: 0,
  view: next,
  ...extra
});

async function renderSection(initial: OwnerSurfaceView, bridgeRunning = true) {
  fixture.getView.mockResolvedValue(initial);
  render(<DispatcherAccessSection accountTabs={tabs} bridgeRunning={bridgeRunning} />);
  await screen.findByRole("region", { name: "Dispatcher access" });
}

const section = () => screen.getByRole("region", { name: "Dispatcher access" });
const button = (name: string | RegExp) => within(section()).getByRole("button", { name });
const noButton = (name: string | RegExp) => within(section()).queryByRole("button", { name });

beforeEach(() => {
  fixture.getView.mockReset();
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

test("while the surface is off only the enable form is reachable, and the Linux limit is stated", async () => {
  await renderSection(view());
  expect(button("Turn on dispatcher access")).toBeTruthy();
  for (const name of [/Rotate/, /Turn off/, /Remove/, /Revoke all/, /Apply template/, /Release slot/]) {
    expect(noButton(name)).toBeNull();
  }
  expect(within(section()).queryByRole("table")).toBeNull();
  expect(within(section()).getByText(/headless Linux owner cannot provision/)).toBeTruthy();
});

test("a disabled surface also offers only turning it on", async () => {
  await renderSection(view({ state: "disabled", credential_id: "dlg_0011" }));
  expect(button("Turn on dispatcher access")).toBeTruthy();
  expect(noButton(/Rotate/)).toBeNull();
  expect(noButton(/Revoke all/)).toBeNull();
});

test("a platform without the surface shows no control at all", async () => {
  await renderSection(view({ state: "unsupported" }));
  expect(within(section()).queryAllByRole("button")).toHaveLength(0);
});

test("a scope file Rust cannot use is reported and nothing can be changed", async () => {
  await renderSection(view({ state: "unusable" }));
  expect(within(section()).getByRole("alert").textContent).toMatch(/cannot be used/);
  expect(within(section()).queryAllByRole("button")).toHaveLength(0);
});

test("enabling sends the chosen scope and shows the secret once, then it is gone from the DOM", async () => {
  await renderSection(view());
  fireEvent.click(within(section()).getByRole("checkbox", { name: "@agent1:example.invalid" }));
  fireEvent.click(within(section()).getByRole("checkbox", { name: "Work room" }));
  const worker = within(section()).getByRole("group", { name: "Template worker" });
  fireEvent.click(within(worker).getByRole("checkbox", { name: "Send" }));
  const ceiling = within(section()).getByRole("group", { name: "Senders that may wake a worker" });
  fireEvent.click(within(ceiling).getByRole("checkbox", { name: "@owner:example.invalid" }));
  fixture.enable.mockResolvedValue(done(onView(), { secret: SECRET }));
  fireEvent.click(button("Turn on dispatcher access"));

  await waitFor(() => expect(fixture.enable).toHaveBeenCalledTimes(1));
  expect(fixture.enable).toHaveBeenCalledWith({
    pool: { [AGENT1]: [ROOM] },
    templates: {
      worker: { read: true, send: true, attachments: false, message_actions: false, draft: false },
      advisor: { read: true, send: false, attachments: false, message_actions: false, draft: false }
    },
    sender_ceiling: { worker: ["@owner:example.invalid"], advisor: [] },
    socket_group: null
  });
  // Shown once, with the instruction not to expect it again.
  expect((await screen.findByTestId("owner-secret")).textContent).toBe(SECRET);
  expect(within(section()).getByText(/will not show it again/)).toBeTruthy();

  fireEvent.click(button("I have stored it"));
  expect(screen.queryByTestId("owner-secret")).toBeNull();
  expect(document.body.textContent).not.toContain(SECRET);
});

test("the secret is not in the DOM after a refresh, a later action or a re-render", async () => {
  await renderSection(onView());
  fixture.rotate.mockResolvedValue(done(onView({ credential_id: "dlg_0022" }), { secret: NEW_SECRET }));
  fireEvent.click(button("Rotate secret"));
  expect((await screen.findByTestId("owner-secret")).textContent).toBe(NEW_SECRET);
  fireEvent.click(button("I have stored it"));

  // A refresh reads a view; a view has no secret, so there is nothing to draw.
  fixture.getView.mockResolvedValue(onView({ credential_id: "dlg_0022" }));
  fireEvent.click(button("Refresh"));
  await waitFor(() => expect(fixture.getView).toHaveBeenCalledTimes(2));
  expect(document.body.textContent).not.toContain(NEW_SECRET);
  expect(document.body.textContent).not.toContain(SECRET);
});

test("another action clears a secret still on screen", async () => {
  await renderSection(onView());
  fixture.rotate.mockResolvedValue(done(onView(), { secret: NEW_SECRET }));
  fireEvent.click(button("Rotate secret"));
  await screen.findByTestId("owner-secret");
  fixture.disable.mockResolvedValue(done(view({ state: "disabled" })));
  fireEvent.click(button("Turn off dispatcher access"));
  await waitFor(() => expect(screen.queryByTestId("owner-secret")).toBeNull());
  expect(document.body.textContent).not.toContain(NEW_SECRET);
});

test("turning it off unbinds the socket and says it revokes no profile", async () => {
  await renderSection(onView());
  expect(within(section()).getByText(/unbinds the socket/)).toBeTruthy();
  expect(within(section()).getByText(/does not revoke profiles/)).toBeTruthy();
  fixture.disable.mockResolvedValue(done(view({ state: "disabled", credential_id: "dlg_0011" })));
  fireEvent.click(button("Turn off dispatcher access"));
  await waitFor(() => expect(fixture.disable).toHaveBeenCalledTimes(1));
  await waitFor(() => expect(noButton(/Rotate/)).toBeNull());
  expect(button("Turn on dispatcher access")).toBeTruthy();
});

test("removing the secret asks first", async () => {
  await renderSection(onView());
  fireEvent.click(button("Remove secret"));
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(fixture.remove).not.toHaveBeenCalled();
  fixture.remove.mockResolvedValue(done(view({ state: "disabled" })));
  fireEvent.click(button("Remove secret"));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(fixture.remove).toHaveBeenCalledTimes(1));
});

test("the scope is shown: the pool, the ceiling per template, the grants and the socket group", async () => {
  await renderSection(onView({ socket_group: 1000 }));
  const scope = within(section()).getByRole("group", { name: "Current scope" });
  expect(within(scope).getByText("@agent1:example.invalid")).toBeTruthy();
  expect(within(scope).getByText(/worker/)).toBeTruthy();
  expect(within(scope).getByText(/@owner:example.invalid/)).toBeTruthy();
  expect(within(scope).getByText(/Socket group: 1000/)).toBeTruthy();
});

test("the audit rows render with caller, request, outcome and reason, and say where the file lives", async () => {
  await renderSection(onView());
  const table = within(section()).getByRole("table", { name: "Recent dispatcher activity" });
  const rows = within(table).getAllByRole("row");
  expect(rows).toHaveLength(3);
  expect(within(rows[1]).getByText("profile/create")).toBeTruthy();
  expect(within(rows[1]).getByText("Dispatcher")).toBeTruthy();
  expect(within(rows[1]).getByText("granted")).toBeTruthy();
  expect(within(rows[2]).getByText("sender_outside_ceiling")).toBeTruthy();
  expect(within(section()).getByText(/append-only/)).toBeTruthy();
  expect(within(section()).getByText(/lives in \/data\/mcp\/owner/)).toBeTruthy();
});

test("a held slot offers Release slot, and only for that slot", async () => {
  await renderSection(onView({
    pool: [
      { account_id: AGENT1, available: true, agent_account: true, scope_rooms: [ROOM], held: true },
      { account_id: AGENT2, available: true, agent_account: true, scope_rooms: [], held: false }
    ],
    held_slots: [AGENT1]
  }));
  const releases = within(section()).getAllByRole("button", { name: /Release slot/ });
  expect(releases).toHaveLength(1);
  fixture.release.mockResolvedValue(done(onView()));
  fireEvent.click(releases[0]);
  await waitFor(() => expect(fixture.release).toHaveBeenCalledWith(AGENT1));
});

test("Revoke all dispatcher profiles asks for confirmation and calls the command once", async () => {
  await renderSection(onView());
  fireEvent.click(button("Revoke all dispatcher profiles"));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByText(/slot is held/)).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(fixture.revokeAll).not.toHaveBeenCalled();

  fixture.revokeAll.mockResolvedValue(done(onView({ dispatcher_profiles: 0 }), { count: 2 }));
  fireEvent.click(button("Revoke all dispatcher profiles"));
  const confirm = within(await screen.findByRole("dialog")).getByRole("button", { name: "Revoke all" });
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  await waitFor(() => expect(fixture.revokeAll).toHaveBeenCalledTimes(1));
});

test("applying a template shows the grant diff first and applies exactly what was shown", async () => {
  await renderSection(onView());
  fixture.preview.mockResolvedValue({
    kind: "preview",
    fingerprint: "fp-1",
    unchanged: 1,
    orphaned: [],
    changes: [{
      profile_id: "prof_b",
      label: "nightly build",
      account_id: AGENT1,
      template: "worker",
      from: readOnly,
      to: { ...readOnly, send: true },
      gained: ["send"],
      lost: []
    }]
  });
  fireEvent.click(button("Apply template to dispatcher profiles"));
  const preview = await screen.findByRole("region", { name: "Template changes" });
  expect(within(preview).getByText("nightly build")).toBeTruthy();
  expect(within(preview).getByText("+ Send")).toBeTruthy();
  // Nothing is applied by looking.
  expect(fixture.apply).not.toHaveBeenCalled();

  fixture.apply.mockResolvedValue(done(onView(), { count: 1 }));
  fireEvent.click(within(preview).getByRole("button", { name: "Apply these changes" }));
  await waitFor(() => expect(fixture.apply).toHaveBeenCalledWith("fp-1"));
  await waitFor(() => expect(screen.queryByRole("region", { name: "Template changes" })).toBeNull());
});

test("a stale preview is reported and the owner looks again", async () => {
  await renderSection(onView());
  fixture.preview.mockResolvedValue({ kind: "preview", fingerprint: "fp-1", unchanged: 0, orphaned: [], changes: [{
    profile_id: "prof_b", label: "x", account_id: AGENT1, template: "worker", from: readOnly, to: { ...readOnly, send: true }, gained: ["send"], lost: []
  }] });
  fireEvent.click(button("Apply template to dispatcher profiles"));
  const preview = await screen.findByRole("region", { name: "Template changes" });
  fixture.apply.mockResolvedValue({ ...done(onView()), ok: false, reason: "stale" });
  fireEvent.click(within(preview).getByRole("button", { name: "Apply these changes" }));
  expect((await within(section()).findByRole("alert")).textContent).toMatch(/changed since/);
});

test("the enable control is disabled while the MCP bridge is off", async () => {
  await renderSection(view(), false);
  expect((button("Turn on dispatcher access") as HTMLButtonElement).disabled).toBe(true);
});

const profile = (id: string, label: string, delegate: boolean): McpProfile => ({
  profile_id: id,
  label,
  account_id: AGENT1,
  read: true, send: false, attachments: false, message_actions: false, draft: false,
  status: "ready",
  connected: false,
  subscribed: false,
  last_seen_ms: null,
  last_rejected_ms: null,
  wake_budget: { room_limit: 5, room_window_ms: 60000, account_limit: 20, account_window_ms: 60000, exempt_senders: [] },
  over_budget: null,
  allowed_rooms: { owner: { rooms: [], spaces: [] }, narrowing: null },
  room_wake: [],
  snippets: [],
  delegate,
  delegate_template: delegate ? "worker" : null
});

test("the dispatcher badge is on a dispatcher profile and on no other", () => {
  render(
    <AgentProfilesSection
      profiles={[profile("prof_a", "My reviewer", false), profile("prof_b", "Nightly build", true)]}
      agentAccounts={[AGENT1]}
      accountTabs={tabs}
    />
  );
  const mine = screen.getByRole("article", { name: "My reviewer" });
  const theirs = screen.getByRole("article", { name: "Nightly build" });
  expect(within(mine).queryByText(/^Dispatcher/)).toBeNull();
  expect(within(theirs).getByText(/^Dispatcher/)).toBeTruthy();
});

function agentAccounts(senders?: Record<string, string[]>): AgentAccounts {
  return {
    accounts: { "@agent1:example.invalid": {}, "@agent2:example.invalid": {} },
    wake_senders: senders
  };
}

test("a per-account sender list says it shadows the device-wide one, and edits that account only", () => {
  const patches: SettingsPatch[] = [];
  render(
    <AgentSenderListsSection
      agentAccounts={agentAccounts({ "@agent1:example.invalid": ["@owner:example.invalid"] })}
      accountTabs={tabs}
      dispatcherAccounts={[AGENT1]}
      isSaving={false}
      onUpdateSettings={patch => patches.push(patch)}
    />
  );
  const note = screen.getByText(/shadows/);
  expect(note.textContent).toMatch(/Added/);
  expect(note.textContent).toMatch(/Removed/);

  const one = screen.getByRole("group", { name: "@agent1:example.invalid" });
  expect(within(one).getByText("@owner:example.invalid")).toBeTruthy();
  // A dispatcher profile shares this list with the dispatcher: the last writer wins.
  expect(within(one).getByText(/last writer wins/)).toBeTruthy();
  fireEvent.click(within(one).getByRole("button", { name: "Use the device-wide list for @agent1:example.invalid" }));
  expect(patches.at(-1)).toEqual({ scope: "app", agent_wake_senders: { user_id: "@agent1:example.invalid", senders: null } });

  const two = screen.getByRole("group", { name: "@agent2:example.invalid" });
  expect(within(two).getByText(/Uses the device-wide list/)).toBeTruthy();
  expect(within(two).queryByText(/last writer wins/)).toBeNull();
  fireEvent.click(within(two).getByRole("button", { name: "Give @agent2:example.invalid its own list" }));
  expect(patches.at(-1)).toEqual({ scope: "app", agent_wake_senders: { user_id: "@agent2:example.invalid", senders: [] } });
});

test("a sender is added to and removed from one account's own list", () => {
  const patches: SettingsPatch[] = [];
  render(
    <AgentSenderListsSection
      agentAccounts={agentAccounts({ "@agent1:example.invalid": ["@owner:example.invalid"] })}
      accountTabs={tabs}
      dispatcherAccounts={[]}
      isSaving={false}
      onUpdateSettings={patch => patches.push(patch)}
    />
  );
  const one = screen.getByRole("group", { name: "@agent1:example.invalid" });
  fireEvent.change(within(one).getByTestId("agent-sender-input"), { target: { value: "@carol:example.org" } });
  fireEvent.click(within(one).getByRole("button", { name: "Add sender" }));
  expect(patches.at(-1)).toEqual({
    scope: "app",
    agent_wake_senders: { user_id: "@agent1:example.invalid", senders: ["@owner:example.invalid", "@carol:example.org"] }
  });
  fireEvent.click(within(one).getByRole("button", { name: "Remove @owner:example.invalid from @agent1:example.invalid" }));
  expect(patches.at(-1)).toEqual({ scope: "app", agent_wake_senders: { user_id: "@agent1:example.invalid", senders: [] } });
});
