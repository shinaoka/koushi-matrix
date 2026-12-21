import { expect, test } from "@playwright/test";
import type { MentionCandidatesTarget } from "../src/domain/types";
import { gotoReadyShell } from "./support/basicOperations";

test("mention projections release evicted targets and the last target on reset (#2628)", async ({
  page
}) => {
  await gotoReadyShell(page);
  // Exercise the production store without a mounted composer holding the last result.
  const refs = await page.evaluateHandle(async () => {
    const base = window.__harness.currentSnapshot();
    window.__harness.unmountApp();
    const store: typeof import("../src/domain/appStore") = await import("/src/domain/appStore.ts");
    store.clearAppStoreSnapshot();
    return Array.from({ length: 8 }, (_, index) => {
      const target: MentionCandidatesTarget = {
        room_id: `!mention-${index}:example.invalid`,
        generation: 1,
        request_id: index + 1,
        surface: "main",
        query: "",
        completeness: "complete",
        room_mention_allowed: "allowed",
        failure_kind: null,
        candidates: []
      };
      store.setAppStoreSnapshot({
        ...base,
        state_generation: index + 1,
        state: {
          ...base.state,
          domain: { ...base.state.domain, mention_candidates: { targets: [target] } }
        }
      });
      const state = store.useAppStore.getState();
      const current = state.snapshot!.state.domain.mention_candidates.targets[0];
      const list = store.selectMentionCandidates(state, target.room_id, "main");
      if (list.length !== 1 || list !== store.selectMentionCandidates(state, target.room_id, "main")) {
        throw new Error("Expected a stable projection for the current target");
      }
      return { target: new WeakRef(current), list: new WeakRef(list) };
    });
  });

  const session = await page.context().newCDPSession(page);
  const survivors = async () => {
    await session.send("HeapProfiler.collectGarbage");
    await session.send("HeapProfiler.collectGarbage");
    return refs.evaluate((entries) => ({
      targets: entries.filter((entry) => entry.target.deref()).length,
      lists: entries.filter((entry) => entry.list.deref()).length
    }));
  };
  try {
    const afterEviction = await survivors();
    await page.evaluate(async () => (await import("/src/domain/appStore.ts")).clearAppStoreSnapshot());
    const afterReset = await survivors();
    expect({ afterEviction, afterReset }).toEqual({
      afterEviction: { targets: 1, lists: 1 },
      afterReset: { targets: 0, lists: 0 }
    });
  } finally {
    await session.detach();
    await refs.dispose();
  }
});
