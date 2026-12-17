/**
 * #2545 stage 4: slot identity helpers for display demand.
 */
import type { TimelineItemId } from "../../domain/coreEvents";

/**
 * The row identity of a slot key, mirroring `display_row_identity` in
 * `koushi-core/src/display_demand_service.rs`: an event row is its event ID; a
 * local echo and a synthetic row are prefixed so they never collide with an
 * event ID.
 */
export function displayRowIdentity(id: TimelineItemId): string {
  if ("Event" in id) return id.Event.event_id;
  if ("Transaction" in id) return `txn:${id.Transaction.transaction_id}`;
  return `syn:${id.Synthetic.synthetic_id}`;
}

/** Whether two committed row lists name the same rows with the same items. */
export function sameDisplayRows<Row extends { row_id: string; item: unknown }>(
  left: readonly Row[],
  right: readonly Row[]
): boolean {
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index += 1) {
    if (left[index]!.row_id !== right[index]!.row_id || left[index]!.item !== right[index]!.item) {
      return false;
    }
  }
  return true;
}
