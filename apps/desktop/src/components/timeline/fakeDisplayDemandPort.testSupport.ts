import type { DisplayDemandPort, ReplaceDisplayDemand } from "../../domain/displayDemand";
import { FakeDisplayDemandCore } from "../../test/fakeDisplayDemandCore";

/** A port backed by the headless Core stand-in, with call recording. */
export function fakePort() {
  const demanded: string[] = [];
  const released: string[] = [];
  const core = new FakeDisplayDemandCore({
    quoteDemanded: (_room, id) => demanded.push(id),
    quoteReleased: (id) => released.push(id)
  });
  const calls = { open: 0, renew: 0, close: 0, replaces: [] as ReplaceDisplayDemand[] };
  const port: DisplayDemandPort = {
    beginRendererConnection: async () => core.handle("begin_display_renderer_connection", {}) as string,
    openView: async (request) => {
      calls.open += 1;
      return core.handle("open_display_view", { request }) as never;
    },
    replace: async (request) => {
      calls.replaces.push(request);
      return core.handle("replace_display_demand", { request }) as never;
    },
    renew: async (request) => {
      calls.renew += 1;
      return core.handle("renew_display_view", { request }) as never;
    },
    close: async (request) => {
      calls.close += 1;
      return core.handle("close_display_view", { request }) as boolean;
    },
    openMediaHandle: async () => ({ kind: "unavailable", validity: "unknown" }),
    closeMediaHandle: async () => false
  };
  return { port, core, calls, demanded, released };
}
