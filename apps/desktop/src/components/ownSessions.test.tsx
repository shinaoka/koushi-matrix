// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import {
  OtherOwnSessionsList,
  SignOutOwnSessionsDialog,
  UnverifiedOwnSessionsDialog,
  otherOwnSessions,
  ownSessionsSignOutRoute
} from "./ownSessions";
import type { AccountManagementState, DeviceTrustLevel, DeviceTrustSummary } from "../domain/types";

afterEach(cleanup);

function device(
  device_id: string,
  trust_level: DeviceTrustLevel,
  last_seen_ts: number | null,
  is_current = false
): DeviceTrustSummary {
  return {
    user_id: "@user:example.invalid",
    device_id,
    trust_level,
    display_name: `Session ${device_id}`,
    last_seen_ts,
    is_current
  };
}

const devices = [
  device("CURRENT", "verified", 5_000, true),
  device("PHONE", "verified", 4_000),
  device("OLD", "unverified", 1_000),
  device("NEW", "unknown", 3_000)
];

it("orders other sessions unverified first, then by last activity, without the current one", () => {
  expect(otherOwnSessions(devices).map((d) => d.device_id)).toEqual(["NEW", "OLD", "PHONE"]);
});

it("names the account and counts in the unverified-sessions dialog", () => {
  const onReview = vi.fn();
  const onLater = vi.fn();
  render(
    <UnverifiedOwnSessionsDialog
      account="Demo User"
      userId="@user:example.invalid"
      homeserver="https://example.invalid"
      alert={{ total_sessions: 4, unverified_sessions: 2 }}
      devices={devices}
      signOutRoute="server"
      onReview={onReview}
      onLater={onLater}
    />
  );
  const dialog = screen.getByRole("dialog");
  expect(within(dialog).getByText("Unverified sessions on Demo User")).toBeTruthy();
  expect(dialog.textContent).toContain("@user:example.invalid");
  expect(dialog.textContent).toContain("https://example.invalid");
  expect(dialog.textContent).toContain("Signed-in sessions: 4. Not verified: 2.");
  const list = within(dialog).getByRole("list", { name: /unverified/i });
  expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
    expect.stringContaining("Session NEW"),
    expect.stringContaining("Session OLD")
  ]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Later" }));
  expect(onLater).toHaveBeenCalledTimes(1);
  fireEvent.click(within(dialog).getByRole("button", { name: "Review sessions" }));
  expect(onReview).toHaveBeenCalledTimes(1);
});

it("lists other sessions or explains why the list is empty", () => {
  const { rerender } = render(<OtherOwnSessionsList devices={[]} label="Other sessions" />);
  expect(screen.queryByRole("list")).toBeNull();
  rerender(<OtherOwnSessionsList devices={[devices[0]]} label="Other sessions" />);
  expect(screen.queryByRole("list")).toBeNull();
  rerender(<OtherOwnSessionsList devices={devices} label="Other sessions" />);
  expect(
    within(screen.getByRole("list", { name: "Other sessions" })).getAllByRole("listitem")
  ).toHaveLength(3);
});

it("routes sign-out to the server page, to Koushi, or to another client (#2304)", () => {
  expect(ownSessionsSignOutRoute(true, "enabled")).toBe("server");
  expect(ownSessionsSignOutRoute(false, "enabled")).toBe("koushi");
  expect(ownSessionsSignOutRoute(false, "unknown")).toBe("none");
  expect(ownSessionsSignOutRoute(false, "disabled")).toBe("none");
});

it("points the popup at Settings when Koushi signs sessions out (#2304)", () => {
  render(
    <UnverifiedOwnSessionsDialog
      account="Demo User"
      userId="@user:example.invalid"
      homeserver="https://example.invalid"
      alert={{ total_sessions: 4, unverified_sessions: 2 }}
      devices={devices}
      signOutRoute="koushi"
      onReview={vi.fn()}
      onLater={vi.fn()}
    />
  );
  const text = screen.getByRole("dialog").textContent ?? "";
  expect(text).toContain("Settings → Sessions");
  expect(text).not.toContain("Manage account & devices");
});

it("offers sign-out per session and for all unverified sessions only when enabled", () => {
  const onSignOut = vi.fn();
  const { rerender } = render(<OtherOwnSessionsList devices={devices} label="Other sessions" />);
  expect(screen.queryByRole("button", { name: /sign out/i })).toBeNull();

  rerender(<OtherOwnSessionsList devices={devices} label="Other sessions" onSignOut={onSignOut} />);
  fireEvent.click(screen.getByRole("button", { name: "Sign out all unverified sessions (2)" }));
  expect(onSignOut).toHaveBeenLastCalledWith([
    expect.objectContaining({ device_id: "NEW" }),
    expect.objectContaining({ device_id: "OLD" })
  ]);
  const rows = within(screen.getByRole("list", { name: "Other sessions" })).getAllByRole("listitem");
  fireEvent.click(within(rows[2]).getByRole("button", { name: "Sign out" }));
  expect(onSignOut).toHaveBeenLastCalledWith([expect.objectContaining({ device_id: "PHONE" })]);
});

it("disables other-session sign-out while another account-management operation is active", () => {
  const onSignOut = vi.fn();
  const { rerender } = render(
    <OtherOwnSessionsList devices={devices} label="Other sessions" onSignOut={onSignOut} />
  );
  const group = screen.getByRole("button", { name: "Sign out all unverified sessions (2)" });
  expect((group as HTMLButtonElement).disabled).toBe(false);

  rerender(
    <OtherOwnSessionsList
      devices={devices}
      label="Other sessions"
      onSignOut={onSignOut}
      signOutDisabled
    />
  );
  expect(
    (screen.getByRole("button", { name: "Sign out all unverified sessions (2)" }) as HTMLButtonElement)
      .disabled
  ).toBe(true);
  const rows = within(screen.getByRole("list", { name: "Other sessions" })).getAllByRole("listitem");
  for (const row of rows) {
    expect(
      (within(row).getByRole("button", { name: "Sign out" }) as HTMLButtonElement).disabled
    ).toBe(true);
  }
});

it("collects the password, dispatches the targets, and closes on success", () => {
  const onSignOut = vi.fn();
  const onCancel = vi.fn();
  const targets = [devices[3], devices[2]];
  const idle: AccountManagementState = { kind: "idle" };
  const { rerender } = render(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="password"
      accountManagement={idle}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("Sign out sessions of @user:example.invalid?");
  const confirm = within(dialog).getByRole("button", { name: "Sign out sessions" });
  expect((confirm as HTMLButtonElement).disabled).toBe(true);
  const password = screen.getByTestId("sign-out-own-sessions-password");
  fireEvent.input(password, { target: { value: "synthetic-password" } });
  fireEvent.click(confirm);
  expect(onSignOut).toHaveBeenCalledWith(["NEW", "OLD"], "synthetic-password");

  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="password"
      accountManagement={{ kind: "working", request_id: 3, operation: "signOutOtherSessions" }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(screen.getByRole("status").textContent).toBe("Signing out sessions…");
  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="password"
      accountManagement={{ kind: "failed", request_id: 3, operation: "signOutOtherSessions", failureKind: "forbidden" }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(screen.getByRole("alert").textContent).toBe(
    "Incorrect password. No session was signed out."
  );
  expect(onCancel).not.toHaveBeenCalled();

  fireEvent.input(screen.getByTestId("sign-out-own-sessions-password"), {
    target: { value: "synthetic-password" }
  });
  fireEvent.click(screen.getByRole("button", { name: "Sign out sessions" }));
  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="password"
      accountManagement={{ kind: "succeeded", request_id: 4, operation: "signOutOtherSessions" }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(onCancel).toHaveBeenCalledTimes(1);
});

it("keeps the sign-out dialog locked while the submitted attempt awaits UIA", () => {
  const onSignOut = vi.fn();
  const onCancel = vi.fn();
  const targets = [devices[3], devices[2]];
  const { rerender } = render(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="noPassword"
      accountManagement={{ kind: "idle" }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  fireEvent.click(screen.getByRole("button", { name: "Sign out sessions" }));
  expect(onSignOut).toHaveBeenCalledTimes(1);
  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="noPassword"
      accountManagement={{
        kind: "awaitingUia",
        request_id: 3,
        flow_id: 30,
        operation: "signOutOtherSessions"
      }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(
    (screen.getByRole("button", { name: "Sign out sessions" }) as HTMLButtonElement).disabled
  ).toBe(true);
});

it("signs out without showing a password field when auth capability is noPassword (#2307)", () => {
  const onSignOut = vi.fn();
  const onCancel = vi.fn();
  const targets = [devices[3], devices[2]];
  const idle: AccountManagementState = { kind: "idle" };
  const { rerender } = render(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="noPassword"
      accountManagement={idle}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  const dialog = screen.getByRole("dialog");
  expect(screen.queryByTestId("sign-out-own-sessions-password")).toBeNull();
  expect(screen.getByTestId("sign-out-own-sessions-no-password").textContent).toBe(
    "No password is needed for this session."
  );
  const confirm = within(dialog).getByRole("button", { name: "Sign out sessions" });
  expect((confirm as HTMLButtonElement).disabled).toBe(false);
  fireEvent.click(confirm);
  expect(onSignOut).toHaveBeenCalledWith(["NEW", "OLD"]);

  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={targets}
      auth="noPassword"
      accountManagement={{ kind: "succeeded", request_id: 1, operation: "signOutOtherSessions" }}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(onCancel).toHaveBeenCalledTimes(1);
});

it("ignores a terminal state left by an earlier sign-out", () => {
  const onSignOut = vi.fn();
  const onCancel = vi.fn();
  const earlier: AccountManagementState = {
    kind: "succeeded",
    request_id: 9,
    operation: "signOutOtherSessions"
  };
  const { rerender } = render(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={[devices[2]]}
      auth="password"
      accountManagement={earlier}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  fireEvent.input(screen.getByTestId("sign-out-own-sessions-password"), {
    target: { value: "synthetic-password" }
  });
  fireEvent.click(screen.getByRole("button", { name: "Sign out sessions" }));
  // The store still shows the earlier success until the core projects the
  // new request: the dialog must stay open and locked.
  rerender(
    <SignOutOwnSessionsDialog
      userId="@user:example.invalid"
      targets={[devices[2]]}
      auth="password"
      accountManagement={earlier}
      onCancel={onCancel}
      onSignOut={onSignOut}
    />
  );
  expect(onCancel).not.toHaveBeenCalled();
  expect(
    (screen.getByRole("button", { name: "Sign out sessions" }) as HTMLButtonElement).disabled
  ).toBe(true);
  // Cancel is never locked, so a dropped request cannot trap the user.
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(onCancel).toHaveBeenCalledTimes(1);
});
