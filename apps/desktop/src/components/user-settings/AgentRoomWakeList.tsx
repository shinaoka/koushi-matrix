import { useState } from "react";
import { api } from "../../backend/appRuntime";
import type { McpRoomWake, McpSetRoomWakeOutcome, RoomWakePolicy } from "../../domain/types";
import { t, type MessageId } from "../../i18n/messages";

const POLICIES: readonly RoomWakePolicy[] = ["mentions", "all", "none"];
const POLICY_LABELS: Record<RoomWakePolicy, MessageId> = {
  all: "settings.agentRoomWakeAll",
  mentions: "settings.agentRoomWakeMentions",
  none: "settings.agentRoomWakeNever"
};

function refusalMessage(outcome: McpSetRoomWakeOutcome): string | null {
  if (outcome.kind === "applied") return null;
  return outcome.reason === "room_not_joined"
    ? t("settings.agentRoomWakeNotJoined")
    : t("settings.agentRoomWakeFailed");
}

/**
 * The rooms of one agent profile with the policy in force and the control that
 * changes it (#2133). Rust projects the rooms and the current policy and
 * decides, at feed intake, what each policy wakes; this renders the rows and
 * sends the owner's choice. The selected value is always Rust's: a change shows
 * only when Rust publishes it, so a refusal leaves the old value in place next
 * to its message.
 */
export function AgentRoomWakeList({ profileId, rooms }: { profileId: string; rooms: readonly McpRoomWake[] }) {
  const [busyRoom, setBusyRoom] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ roomId: string; message: string } | null>(null);

  async function change(room: McpRoomWake, policy: RoomWakePolicy) {
    if (busyRoom !== null || policy === room.policy) return;
    setBusyRoom(room.room_id);
    setFailure(null);
    try {
      const message = refusalMessage(await api.setAgentRoomWake(profileId, room.room_id, policy));
      if (message) setFailure({ roomId: room.room_id, message });
    } catch {
      setFailure({ roomId: room.room_id, message: t("settings.agentRoomWakeFailed") });
    } finally {
      setBusyRoom(null);
    }
  }

  return (
    <section className="settings-profile-rooms" aria-label={t("settings.agentRoomWake")}>
      <h5>{t("settings.agentRoomWake")}</h5>
      <p className="settings-assistants-note">{t("settings.agentRoomWakeHint")}</p>
      {rooms.length === 0 ? <p className="settings-assistants-note">{t("settings.agentRoomWakeNone")}</p> : null}
      <ul className="settings-profile-room-list">
        {rooms.map(room => (
          <li key={room.room_id} className="settings-profile-room" data-room-policy={room.policy}>
            <span className="settings-assistant-identity">
              <strong dir="auto">{room.name}</strong>
              {room.is_dm ? <span className="settings-toggle-description">{t("settings.agentRoomWakeDm")}</span> : null}
            </span>
            <select
              value={room.policy}
              disabled={busyRoom !== null}
              aria-label={t("settings.agentRoomWakeRoomLabel", { room: room.name })}
              onChange={event => void change(room, event.currentTarget.value as RoomWakePolicy)}
            >
              {POLICIES.map(policy => (
                <option key={policy} value={policy}>{t(POLICY_LABELS[policy])}</option>
              ))}
            </select>
            {failure?.roomId === room.room_id ? (
              <p className="profile-settings-hint" role="alert">{failure.message}</p>
            ) : null}
          </li>
        ))}
      </ul>
    </section>
  );
}
