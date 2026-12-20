import type { Page } from "@playwright/test";
import type { ReplaceDisplayDemand } from "../../src/domain/displayDemand";

/** Inspect the actual IPC request. Only the latest set per pane is current. */
export async function currentDisplayEntries(page: Page) {
  return page.evaluate(() => {
    const latest = new Map<string, ReplaceDisplayDemand>();
    for (const { args } of window.__harness.invocationsOf("replace_display_demand")) {
      const request = args.request as ReplaceDisplayDemand;
      latest.set(request.view, request);
    }
    for (const { args } of window.__harness.invocationsOf("close_display_view")) {
      latest.delete((args.request as { view: string }).view);
    }
    return [...latest.values()].flatMap(({ entries }) => entries);
  });
}
