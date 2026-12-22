import { describe, expect, it } from "vitest";

import {
  ComposerDraftRendererRetiredError,
  createComposerDraftLifecycleRegistry,
  type ComposerDraftLeaseSnapshot,
  type ComposerDraftLifecycleBackend,
  type ComposerDraftScope
} from "./composerDraftLifecycle";
import { documentFromText } from "./composerDocument";
import { parseComposerDraftRevision } from "./composerDraftRevision";

function account(name: string) {
  return {
    homeserver: `https://${name}.invalid`,
    user_id: `@${name}:invalid`,
    device_id: `${name}-device`
  };
}

function main(owner: ReturnType<typeof account>, roomId: string): ComposerDraftScope {
  return { account: owner, target: { kind: "main", room_id: roomId } };
}

function thread(
  owner: ReturnType<typeof account>,
  roomId: string,
  rootId: string
): ComposerDraftScope {
  return {
    account: owner,
    target: { kind: "thread", room_id: roomId, root_event_id: rootId }
  };
}

function revision(value: number | string) {
  return parseComposerDraftRevision(String(value));
}

function immediateBackend(): ComposerDraftLifecycleBackend {
  let nextLease = 1;
  return {
    begin: async () => "1",
    acquire: async (_scope, rendererGeneration) => ({
      rendererGeneration,
      leaseId: String(nextLease++),
      revision: revision(0),
      lastAcceptedClearRevision: revision(0),
      hasAuthoritativeContent: false
    }),
    release: async () => {}
  };
}

function backendAt(
  capturedRevision: string,
  lastAcceptedClearRevision = "0"
): ComposerDraftLifecycleBackend {
  return {
    begin: async () => "1",
    acquire: async (_scope, rendererGeneration) => ({
      rendererGeneration,
      leaseId: "lease-large",
      revision: revision(capturedRevision),
      lastAcceptedClearRevision: revision(lastAcceptedClearRevision),
      hasAuthoritativeContent: true
    }),
    release: async () => {}
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("composer draft lifecycle registry", () => {
  it("uses the opaque backend renderer generation for lease acquisition", async () => {
    const acquiredGenerations: string[] = [];
    let beginCount = 0;
    const backend = {
      begin: async () => {
        beginCount += 1;
        return "2";
      },
      acquire: async (_scope: ComposerDraftScope, rendererGeneration: string) => {
        acquiredGenerations.push(rendererGeneration);
        return {
          rendererGeneration,
          leaseId: "opaque-generation-lease",
          revision: revision(0),
          lastAcceptedClearRevision: revision(0),
          hasAuthoritativeContent: false
        };
      },
      release: async () => {}
    } as ComposerDraftLifecycleBackend;
    const registry = createComposerDraftLifecycleRegistry(backend);

    await registry.activate(main(account("opaque-generation"), "room"));

    expect(beginCount).toBe(1);
    expect(acquiredGenerations).toEqual(["2"]);
  });

  it("begins and uses the next backend generation after revocation", async () => {
    const backendGenerations = ["2", "17"];
    const acquiredGenerations: string[] = [];
    const backend = {
      begin: async () => backendGenerations.shift()!,
      acquire: async (_scope: ComposerDraftScope, rendererGeneration: string) => {
        acquiredGenerations.push(rendererGeneration);
        return {
          rendererGeneration,
          leaseId: `lease-${rendererGeneration}`,
          revision: revision(0),
          lastAcceptedClearRevision: revision(0),
          hasAuthoritativeContent: false
        };
      },
      release: async () => {}
    } as ComposerDraftLifecycleBackend;
    const registry = createComposerDraftLifecycleRegistry(backend);
    const owner = account("next-generation");

    await registry.activate(main(owner, "first-room"));
    registry.revokeRendererGeneration();
    await registry.activate(main(owner, "second-room"));

    expect(backendGenerations).toEqual([]);
    expect(acquiredGenerations).toEqual(["2", "17"]);
  });

  it("uses the backend current generation after a fresh registry remount", async () => {
    let backendGeneration = 1;
    const acquiredGenerations: string[] = [];
    const backend = {
      begin: async () => String(++backendGeneration),
      acquire: async (_scope: ComposerDraftScope, rendererGeneration: string) => {
        acquiredGenerations.push(rendererGeneration);
        return {
          rendererGeneration,
          leaseId: `lease-${rendererGeneration}`,
          revision: revision(0),
          lastAcceptedClearRevision: revision(0),
          hasAuthoritativeContent: false
        };
      },
      release: async () => {}
    } as ComposerDraftLifecycleBackend;
    const owner = account("fresh-registry");

    await createComposerDraftLifecycleRegistry(backend).activate(main(owner, "first-room"));
    await createComposerDraftLifecycleRegistry(backend).activate(main(owner, "second-room"));

    expect(acquiredGenerations).toEqual(["2", "3"]);
  });

  it("reports debounced and in-flight persists as pending for a renderer swap (#2626)", async () => {
    const scope = main(account("swap-readiness"), "swap-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    await registry.activate(scope);
    expect(registry.hasPendingPersistence()).toBe(false);

    registry.setDebounce(scope, 7);
    expect(registry.hasPendingPersistence()).toBe(true);
    expect(registry.clearDebounce(scope)).toBe(7);
    expect(registry.hasPendingPersistence()).toBe(false);

    const capture = registry.beginOperation(scope);
    expect(registry.hasPendingPersistence()).toBe(true);
    registry.settleOperation(capture);
    expect(registry.hasPendingPersistence()).toBe(false);
  });

  it("does not roll back a locally advanced revision while its lease is live", async () => {
    const owner = account("live-observe");
    const scope = main(owner, "live-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("5", "4"));
    await registry.activate(scope);
    expect(registry.nextDraft(scope)).toBe("6");

    registry.observe(scope, revision(5), revision(4), true);

    expect(registry.snapshot(scope)).toMatchObject({
      revision: "6",
      lastAcceptedClearRevision: "4"
    });
    expect(registry.nextDraft(scope)).toBe("7");
  });

  it.each(["response-first", "accepted-clear-first"] as const)(
    "reserves an accepted successor before %s completion",
    async (order) => {
      const owner = account(`reserved-${order}`);
      const scope = main(owner, "reserved-room");
      const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
      const lease = await registry.activate(scope);
      registry.setActiveOverlay(scope, documentFromText("submitted"), revision(1));
      const capture = registry.beginOperation(scope);

      expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");
      if (order === "accepted-clear-first") {
        expect(registry.observe(scope, revision(2), revision(2), false)).toBe(true);
      }

      expect(
        registry.settleOperationCompletion(capture, lease.leaseId, revision(1))
      ).toBe(true);
      expect(registry.snapshot(scope)).toMatchObject({
        revision: "2",
        lastAcceptedClearRevision:
          order === "accepted-clear-first" ? "2" : "0"
      });
    }
  );

  it("rejects an old completion after an accepted clear and newer local input", async () => {
    const owner = account("accepted-clear-newer");
    const scope = main(owner, "accepted-clear-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    const lease = await registry.activate(scope);
    registry.setActiveOverlay(scope, documentFromText("submitted"), revision(1));
    const capture = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");
    expect(registry.observe(scope, revision(2), revision(2), false)).toBe(true);

    const newerRevision = registry.nextDraft(scope);
    registry.setActiveOverlay(scope, documentFromText("newer input"), newerRevision);

    expect(newerRevision).toBe("3");
    expect(
      registry.settleOperationCompletion(capture, lease.leaseId, revision(1))
    ).toBe(false);
    expect(registry.activeOverlay(scope)).toEqual({
      document: documentFromText("newer input"),
      revision: "3"
    });
    expect(registry.snapshot(scope)).toMatchObject({
      revision: "3",
      lastAcceptedClearRevision: "2"
    });
  });

  it("releases a rejected reservation so an unchanged retry submits the same revision", async () => {
    const owner = account("release-rejected");
    const scope = main(owner, "release-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    const lease = await registry.activate(scope);
    const capture = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");

    // Core never accepted, so the operation settles as rejected. Without the
    // release the local revision stays "2" and the unchanged retry is fenced
    // off by Core, which still stores "1".
    expect(
      registry.settleOperation(capture, { releaseAcceptedRevision: true })
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "1" });

    const retry = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(retry, revision(1))).toBe("2");
    expect(
      registry.settleOperationCompletion(retry, lease.leaseId, revision(1))
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "2" });
  });

  it("keeps a rejected reservation that a newer local edit depends on", async () => {
    const owner = account("release-newer");
    const scope = main(owner, "release-newer-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");
    expect(registry.nextDraft(scope)).toBe("3");

    expect(
      registry.settleOperation(capture, { releaseAcceptedRevision: true })
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "3" });
  });

  it.each(["first-first", "last-first"] as const)(
    "releases stacked failed reservations back to the stored revision (%s)",
    async (order) => {
      const owner = account(`stacked-${order}`);
      const scope = main(owner, "stacked-room");
      const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
      await registry.activate(scope);
      const first = registry.beginOperation(scope);
      expect(registry.reserveAcceptedRevision(first, revision(1))).toBe("2");
      const second = registry.beginOperation(scope);
      expect(registry.reserveAcceptedRevision(second, revision(2))).toBe("3");

      if (order === "first-first") {
        expect(
          registry.settleOperation(first, { releaseAcceptedRevision: true })
        ).toBe(true);
        expect(registry.snapshot(scope)).toMatchObject({ revision: "3" });
        expect(
          registry.settleOperation(second, { releaseAcceptedRevision: true })
        ).toBe(true);
      } else {
        expect(
          registry.settleOperation(second, { releaseAcceptedRevision: true })
        ).toBe(true);
        expect(registry.snapshot(scope)).toMatchObject({ revision: "2" });
        expect(
          registry.settleOperation(first, { releaseAcceptedRevision: true })
        ).toBe(true);
      }
      expect(registry.snapshot(scope)).toMatchObject({ revision: "1" });
    }
  );

  it("a retired generation's failed reservation cannot roll back a replacement edit", async () => {
    const owner = account("retired-release");
    const scope = main(owner, "retired-release-room");
    let generation = 0;
    const registry = createComposerDraftLifecycleRegistry({
      begin: async () => String(++generation),
      acquire: async (_scope, rendererGeneration) => ({
        rendererGeneration,
        leaseId: `lease-${rendererGeneration}`,
        revision: revision(1),
        lastAcceptedClearRevision: revision(0),
        hasAuthoritativeContent: true
      }),
      release: async () => {}
    });
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");

    registry.revokeRendererGeneration();
    await registry.activate(scope);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "1" });
    expect(registry.nextDraft(scope)).toBe("2");

    // The retired operation settles, but the replacement generation's edit stays.
    expect(
      registry.settleOperation(capture, { releaseAcceptedRevision: true })
    ).toBe(false);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "2" });
  });

  it("keeps an edit made between two reservations when both fail", async () => {
    const owner = account("release-between");
    const scope = main(owner, "release-between-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    await registry.activate(scope);
    const first = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(first, revision(1))).toBe("2");
    // The user edits while the first send is in flight.
    expect(registry.nextDraft(scope)).toBe("3");
    const second = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(second, revision(3))).toBe("4");

    expect(
      registry.settleOperation(second, { releaseAcceptedRevision: true })
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "3" });
    expect(
      registry.settleOperation(first, { releaseAcceptedRevision: true })
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "3" });
  });

  it("does not release a revision an authoritative snapshot already confirmed", async () => {
    const owner = account("release-authoritative");
    const scope = main(owner, "release-authoritative-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);
    expect(registry.reserveAcceptedRevision(capture, revision(1))).toBe("2");

    // Core accepted and the snapshot arrived, then the invocation failed as
    // unknown. The observed advance must not be handed back.
    registry.observe(scope, revision(2), revision(2), false);
    expect(
      registry.settleOperation(capture, { releaseAcceptedRevision: true })
    ).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({
      revision: "2",
      lastAcceptedClearRevision: "2"
    });
  });

  it("clears only an overlay older than the Rust accepted-clear token", async () => {
    const owner = account("overlay-clear");
    const scope = main(owner, "overlay-room");
    const registry = createComposerDraftLifecycleRegistry(backendAt("1"));
    await registry.activate(scope);
    registry.setActiveOverlay(scope, documentFromText("submitted"), revision(1));
    const capture = registry.beginOperation(scope);
    registry.reserveAcceptedRevision(capture, revision(1));

    expect(registry.observe(scope, revision(2), revision(2), false)).toBe(true);
    expect(registry.activeOverlay(scope)).toBeNull();

    const newerRevision = registry.nextDraft(scope);
    registry.setActiveOverlay(scope, documentFromText("newer"), newerRevision);
    expect(registry.observe(scope, revision(3), revision(2), true)).toBe(false);
    expect(registry.activeOverlay(scope)).toEqual({
      document: documentFromText("newer"),
      revision: "3"
    });
  });

  it("bounds room and thread quiescent entries by lifecycle order", async () => {
    const owner = account("bounds");
    const registry = createComposerDraftLifecycleRegistry(immediateBackend());
    const oldestMain = main(owner, "z-oldest");
    const oldestThread = thread(owner, "z-room", "z-oldest-root");
    const touchedMain = main(owner, "middle-main");
    const touchedThread = thread(owner, "middle-room", "middle-root");

    registry.observe(oldestMain, revision(0), revision(0), false);
    for (let index = 1; index < 128; index += 1) {
      registry.observe(main(owner, `main-${index}`), revision(0), revision(0), false);
    }
    registry.observe(oldestThread, revision(0), revision(0), false);
    for (let index = 1; index < 256; index += 1) {
      registry.observe(
        thread(owner, `thread-room-${index}`, `root-${index}`),
        revision(0),
        revision(0),
        false
      );
    }
    registry.observe(touchedMain, revision(0), revision(0), false);
    registry.observe(touchedThread, revision(0), revision(0), false);
    await registry.activate(touchedMain);
    await registry.deactivate(touchedMain);
    await registry.activate(touchedThread);
    await registry.deactivate(touchedThread);

    const newestMain = main(owner, "a-newest-main");
    const newestThread = thread(owner, "a-newest-room", "a-newest-root");
    registry.observe(newestMain, revision(0), revision(0), false);
    registry.observe(newestThread, revision(0), revision(0), false);

    expect(registry.counts()).toEqual({
      quiescentMain: 128,
      quiescentThread: 256,
      protected: 0
    });
    expect(registry.has(oldestMain)).toBe(false);
    expect(registry.has(oldestThread)).toBe(false);
    expect(registry.has(touchedMain)).toBe(true);
    expect(registry.has(touchedThread)).toBe(true);
    expect(registry.has(newestMain)).toBe(true);
    expect(registry.has(newestThread)).toBe(true);
  });

  it("protects authoritative content active timers and pending operations", async () => {
    const owner = account("protected");
    const registry = createComposerDraftLifecycleRegistry(immediateBackend());
    const protectedScopes = [
      main(owner, "content"),
      main(owner, "active"),
      main(owner, "timer"),
      thread(owner, "operation-room", "operation-root"),
      thread(owner, "overlay-room", "overlay-root")
    ];
    registry.observe(protectedScopes[0], revision(1), revision(0), true);
    await registry.activate(protectedScopes[1]);
    registry.observe(protectedScopes[2], revision(1), revision(0), false);
    registry.setDebounce(protectedScopes[2], 7);
    registry.observe(protectedScopes[3], revision(1), revision(0), false);
    await registry.activate(protectedScopes[3]);
    registry.beginOperation(protectedScopes[3]);
    registry.observe(protectedScopes[4], revision(1), revision(0), false);
    registry.setActiveOverlay(protectedScopes[4], documentFromText("typed"), revision(1));

    for (let index = 0; index < 140; index += 1) {
      registry.observe(main(owner, `churn-main-${index}`), revision(0), revision(0), false);
    }
    for (let index = 0; index < 270; index += 1) {
      registry.observe(
        thread(owner, `churn-room-${index}`, `churn-root-${index}`),
        revision(0),
        revision(0),
        false
      );
    }

    expect(registry.counts()).toEqual({
      quiescentMain: 128,
      quiescentThread: 256,
      protected: 5
    });
    for (const scope of protectedScopes) {
      expect(registry.has(scope)).toBe(true);
    }
  });

  it("retires protected entries after flush and settlement", async () => {
    const owner = account("settlement");
    const registry = createComposerDraftLifecycleRegistry(immediateBackend());
    const scope = main(owner, "settle");
    registry.observe(scope, revision(1), revision(1), false);
    registry.setDebounce(scope, 3);
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);

    registry.clearDebounce(scope);
    expect(registry.counts().protected).toBe(1);
    expect(registry.settleOperation(capture)).toBe(true);
    await registry.deactivate(scope);

    expect(registry.counts()).toEqual({
      quiescentMain: 1,
      quiescentThread: 0,
      protected: 0
    });
  });

  it("waits for admitted operations before releasing an active lease", async () => {
    const owner = account("deactivate-barrier");
    const scope = main(owner, "barrier-room");
    let releaseCount = 0;
    const registry = createComposerDraftLifecycleRegistry({
      ...immediateBackend(),
      release: async () => {
        releaseCount += 1;
      }
    });
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);

    const deactivation = registry.deactivate(scope);
    await Promise.resolve();
    expect(releaseCount).toBe(0);

    expect(registry.settleOperation(capture)).toBe(true);
    await deactivation;
    expect(releaseCount).toBe(1);
  });

  it.each(["response-first", "accepted-clear-first"] as const)(
    "settles exact large terminal revision when %s",
    async (order) => {
      const captured = revision("9007199254740993");
      const accepted = revision("9007199254740994");
      const owner = account(`terminal-${order}`);
      const scope = main(owner, "large-order-room");
      const registry = createComposerDraftLifecycleRegistry(
        backendAt(captured)
      );
      const lease = await registry.activate(scope);
      const capture = registry.beginOperation(scope);
      const response = deferred<void>();
      const completion = response.promise.then(() =>
        registry.settleOperationCompletion(
          capture,
          lease.leaseId,
          captured
        )
      );

      if (order === "accepted-clear-first") {
        registry.observe(scope, accepted, accepted, false);
        response.resolve();
        await expect(completion).resolves.toBe(true);
      } else {
        response.resolve();
        await expect(completion).resolves.toBe(true);
        registry.observe(scope, accepted, accepted, false);
      }

      expect(registry.snapshot(scope)).toMatchObject({
        revision: accepted,
        lastAcceptedClearRevision: accepted
      });
      expect(typeof registry.snapshot(scope)?.revision).toBe("string");
    }
  );

  it("rejects late completion from a retired renderer generation", async () => {
    const owner = account("retired");
    const registry = createComposerDraftLifecycleRegistry(backendAt("4", "3"));
    const scope = main(owner, "retired-room");
    registry.setActiveOverlay(scope, documentFromText("new input"), revision(4));
    await registry.activate(scope);
    const capture = registry.beginOperation(scope);

    registry.revokeRendererGeneration();

    expect(registry.settleOperation(capture)).toBe(false);
    expect(registry.has(scope)).toBe(true);
    expect(registry.snapshot(scope)).toMatchObject({
      revision: "4",
      lastAcceptedClearRevision: "3"
    });
  });

  it("isolates complete account main and thread scopes", () => {
    const ownerA = account("account-a");
    const ownerB = account("account-b");
    const registry = createComposerDraftLifecycleRegistry(immediateBackend());
    const mainA = main(ownerA, "same-room");
    const mainB = main(ownerB, "same-room");
    const threadA = thread(ownerA, "same-room", "same-root");
    const threadB = thread(ownerB, "same-room", "same-root");
    registry.observe(mainA, revision(7), revision(6), true);
    registry.observe(threadA, revision(9), revision(8), false);
    registry.observe(mainB, revision(2), revision(1), false);
    registry.observe(threadB, revision(3), revision(2), true);

    registry.nextDraft(mainA);
    registry.nextDraft(threadA);

    expect(registry.snapshot(mainB)).toMatchObject({
      revision: "2",
      lastAcceptedClearRevision: "1"
    });
    expect(registry.snapshot(threadB)).toMatchObject({
      revision: "3",
      lastAcceptedClearRevision: "2"
    });
  });

  it("rehydrates rather than max-merging a fresh lease generation", async () => {
    const owner = account("rehydrate");
    const scope = main(owner, "rehydrate-room");
    const acquire = deferred<ComposerDraftLeaseSnapshot>();
    const backend: ComposerDraftLifecycleBackend = {
      begin: async () => "1",
      acquire: () => acquire.promise,
      release: async () => {}
    };
    const registry = createComposerDraftLifecycleRegistry(backend);
    registry.observe(scope, revision(12), revision(11), false);

    const activation = registry.activate(scope);
    registry.setActiveOverlay(scope, documentFromText("typed during acquire"), null);
    acquire.resolve({
      rendererGeneration: "1",
      leaseId: "lease",
      revision: revision(3),
      lastAcceptedClearRevision: revision(2),
      hasAuthoritativeContent: false
    });
    await activation;

    expect(registry.snapshot(scope)).toMatchObject({
      revision: "3",
      lastAcceptedClearRevision: "2"
    });
  });

  it("rejects an acquire that resolves after renderer revocation", async () => {
    const owner = account("late-acquire");
    const scope = main(owner, "late-room");
    const acquire = deferred<ComposerDraftLeaseSnapshot>();
    const backend: ComposerDraftLifecycleBackend = {
      begin: async () => "1",
      acquire: () => acquire.promise,
      release: async () => {}
    };
    const registry = createComposerDraftLifecycleRegistry(backend);
    const activation = registry.activate(scope);
    registry.revokeRendererGeneration();
    acquire.resolve({
      rendererGeneration: "1",
      leaseId: "late",
      revision: revision(1),
      lastAcceptedClearRevision: revision(0),
      hasAuthoritativeContent: false
    });

    await expect(activation).rejects.toBeInstanceOf(ComposerDraftRendererRetiredError);
    expect(registry.snapshot(scope)).toMatchObject({ revision: "0" });
  });
});
