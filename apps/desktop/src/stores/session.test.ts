import { QueryClient } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invalidateScope, queryKeys, scopeToQueryKeys } from "../lib/queryClient";
import {
  makeCapabilities,
  makeProvider,
  makeSettings,
  makeSnapshot,
  FAKE_READY_STATUS,
} from "../test/fixtures";
import {
  providerDisplayName,
  providerVersion,
  resetSessionStore,
  selectPrimaryProvider,
  selectPrimaryProviderId,
  useSessionStore,
} from "./session";

const store = () => useSessionStore.getState();

beforeEach(() => {
  resetSessionStore();
});

describe("session store: hydrate", () => {
  it("loads providers, settings and seq from the snapshot", () => {
    const settings = makeSettings({ ui: { theme: "dark", language: "ru", close_to_tray: true, notifications: false } });
    store().hydrateFromSnapshot(makeSnapshot({ seq: 7, settings }));

    const state = store();
    expect(state.lastSeq).toBe(7);
    expect(state.bootstrapped).toBe(true);
    expect(state.settings).toEqual(settings);
    expect(state.providers).toHaveLength(1);
    expect(selectPrimaryProvider(state)?.id).toBe("fake");
    expect(selectPrimaryProviderId(state)).toBe("fake");
    expect(providerDisplayName(state.providers[0]!)).toBe("Fake Provider");
    expect(providerVersion(state.providers[0]!)).toBe("1.0.0");
  });

  it("hydrates and updates the helper state from snapshot and events", () => {
    expect(store().helperState).toEqual({ state: "inactive" });
    store().hydrateFromSnapshot(
      makeSnapshot({
        helper_state: { state: "unavailable", code: "helper_uac_declined", message: "declined" },
      }),
    );
    expect(store().helperState).toEqual({
      state: "unavailable",
      code: "helper_uac_declined",
      message: "declined",
    });
    store().setHelperState({ state: "active", version: "0.1.0", pid: 77 });
    expect(store().helperState).toEqual({ state: "active", version: "0.1.0", pid: 77 });
    store().setHelperState({ state: "inactive" });
    expect(store().helperState).toEqual({ state: "inactive" });
  });

  it("tracks seq monotonically and ignores regressions", () => {
    store().setLastSeq(5);
    store().setLastSeq(3);
    expect(store().lastSeq).toBe(5);
    store().setLastSeq(9);
    expect(store().lastSeq).toBe(9);
  });
});

describe("session store: provider_status_changed", () => {
  it("updates the provider identified by a ready status and keeps capabilities", () => {
    const customCaps = makeCapabilities({ pinning: false });
    store().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider({ capabilities: customCaps }),
          makeProvider({
            id: "other",
            status: { state: "ready", id: "other", name: "Other" },
            capabilities: makeCapabilities({ install: false }),
          }),
        ],
      }),
    );

    const applied = store().setProviderStatus({
      state: "ready",
      id: "other",
      name: "Other Provider",
      version: "2.0.0",
      cli_available: false,
    });
    expect(applied).toBe(true);
    const other = store().providers[1]!;
    expect(other.status).toEqual({
      state: "ready",
      id: "other",
      name: "Other Provider",
      version: "2.0.0",
      cli_available: false,
    });
    expect(other.capabilities.install).toBe(false);
    expect(store().providers[0]!.status).toEqual(FAKE_READY_STATUS);
  });

  it("updates the single provider for statuses that carry no id", () => {
    store().hydrateFromSnapshot(makeSnapshot({ providers: [makeProvider()] }));
    const applied = store().setProviderStatus({
      state: "degraded",
      reason: "no_usable_sources",
      details: "winget source missing",
    });
    expect(applied).toBe(true);
    expect(store().providers[0]!.status).toEqual({
      state: "degraded",
      reason: "no_usable_sources",
      details: "winget source missing",
    });
    // Capabilities survive the status replacement.
    expect(store().providers[0]!.capabilities.search).toBe(true);
  });

  it("asks the caller to refresh the snapshot when the target is ambiguous", () => {
    store().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider(),
          makeProvider({ id: "second", status: { state: "ready", id: "second", name: "Second" } }),
        ],
      }),
    );

    // degraded/unavailable/checking carry no provider id and there are two providers.
    expect(store().setProviderStatus({ state: "unavailable", reason: "timeout" })).toBe(false);
    expect(store().providers[0]!.status).toEqual(FAKE_READY_STATUS);

    // A ready status for an unknown id is not applied either.
    expect(
      store().setProviderStatus({ state: "ready", id: "missing", name: "Missing" }),
    ).toBe(false);

    // No providers at all → caller refreshes.
    resetSessionStore();
    expect(store().setProviderStatus({ state: "checking" })).toBe(false);
  });
});

describe("session store: settings and provider changes", () => {
  it("applySettings replaces the settings document", () => {
    store().hydrateFromSnapshot(makeSnapshot());
    const updated = makeSettings({ ui: { theme: "light", language: "en", close_to_tray: false, notifications: true } });
    store().applySettings(updated);
    expect(store().settings).toEqual(updated);
  });

  it("reset clears every field", () => {
    store().hydrateFromSnapshot(makeSnapshot({ seq: 4 }));
    store().setResyncing(true);
    store().reset();
    expect(store().providers).toEqual([]);
    expect(store().settings).toBeNull();
    expect(store().lastSeq).toBe(0);
    expect(store().bootstrapped).toBe(false);
    expect(store().resyncing).toBe(false);
  });
});

describe("data_changed scope → query invalidation mapping", () => {
  it("maps each DataScope to the expected query-key prefixes", () => {
    expect(scopeToQueryKeys("installed")).toEqual([["installed"]]);
    expect(scopeToQueryKeys("upgrades")).toEqual([["upgrades"]]);
    expect(scopeToQueryKeys("history")).toEqual([["history"]]);
    expect(scopeToQueryKeys("sources")).toEqual([["sources"]]);
    // providers are refreshed through app_snapshot(), not through a query cache.
    expect(scopeToQueryKeys("providers")).toEqual([]);
  });

  it("invalidateScope invalidates matching queries and skips providers", () => {
    const client = new QueryClient();
    const spy = vi.spyOn(client, "invalidateQueries").mockResolvedValue();

    invalidateScope(client, "installed");
    invalidateScope(client, "upgrades");
    invalidateScope(client, "history");
    invalidateScope(client, "sources");
    invalidateScope(client, "providers");

    expect(spy).toHaveBeenCalledTimes(4);
    expect(spy).toHaveBeenNthCalledWith(1, { queryKey: ["installed"] });
    expect(spy).toHaveBeenNthCalledWith(2, { queryKey: ["upgrades"] });
    expect(spy).toHaveBeenNthCalledWith(3, { queryKey: ["history"] });
    expect(spy).toHaveBeenNthCalledWith(4, { queryKey: ["sources"] });
  });

  it("query keys nest under their scope prefix so prefix invalidation matches", () => {
    expect(queryKeys.installed("fake")[0]).toBe("installed");
    expect(queryKeys.upgrades("fake")[0]).toBe("upgrades");
    expect(queryKeys.history({ state: "failed" })[0]).toBe("history");
    expect(queryKeys.search("fake", "git")).toEqual(["search", "fake", "git", null]);
    expect(queryKeys.search("winget", "git", ["winget"])).toEqual([
      "search",
      "winget",
      "git",
      ["winget"],
    ]);
    expect(queryKeys.sources("winget")).toEqual(["sources", "winget"]);
    expect(queryKeys.sources("winget")[0]).toBe("sources");
    expect(queryKeys.details("fake", "fake:git.git@")).toEqual(["details", "fake", "fake:git.git@"]);
    expect(queryKeys.jobLog("job-1")).toEqual(["jobLog", "job-1"]);
  });
});
