// Session store: providers (status + capabilities), settings, elevated helper state, event
// sequence cursor and bootstrap/resync flags. Hydrated from `AppSnapshotDto` and kept up to
// date from `app://event` envelopes (provider_status_changed / helper_state_changed /
// settings_changed).

import { create } from "zustand";
import type {
  ApiError,
  AppSnapshotDto,
  HelperStateDto,
  ProviderSnapshotDto,
  ProviderStatusDto,
  SettingsDto,
} from "../bindings";

export interface SessionState {
  providers: ProviderSnapshotDto[];
  settings: SettingsDto | null;
  /** Elevated helper connection state (hydrated from snapshot, updated by events). */
  helperState: HelperStateDto;
  /** Last applied global event sequence number. */
  lastSeq: number;
  bootstrapped: boolean;
  /** `true` while a resync snapshot is being fetched. */
  resyncing: boolean;
  bootstrapError: ApiError | null;

  hydrateFromSnapshot: (snapshot: AppSnapshotDto) => void;
  /**
   * Applies a `provider_status_changed` event. The DTO carries the provider id only in
   * the `ready` state, so the target is resolved by id when possible and otherwise only
   * when a single provider is registered. Returns `false` when the target is ambiguous
   * and the caller should refresh the snapshot instead.
   */
  setProviderStatus: (status: ProviderStatusDto) => boolean;
  /** Applies a `helper_state_changed` event (no query invalidation). */
  setHelperState: (state: HelperStateDto) => void;
  applySettings: (settings: SettingsDto) => void;
  setLastSeq: (seq: number) => void;
  setResyncing: (resyncing: boolean) => void;
  setBootstrapped: (bootstrapped: boolean) => void;
  setBootstrapError: (error: ApiError | null) => void;
  reset: () => void;
}

const DATA_DEFAULTS = {
  providers: [] as ProviderSnapshotDto[],
  settings: null as SettingsDto | null,
  helperState: { state: "inactive" } as HelperStateDto,
  lastSeq: 0,
  bootstrapped: false,
  resyncing: false,
  bootstrapError: null as ApiError | null,
};

export const useSessionStore = create<SessionState>((set, get) => ({
  ...DATA_DEFAULTS,

  hydrateFromSnapshot: (snapshot) => {
    set({
      providers: snapshot.providers,
      settings: snapshot.settings,
      helperState: snapshot.helper_state,
      lastSeq: snapshot.seq,
      bootstrapped: true,
      bootstrapError: null,
    });
  },

  setProviderStatus: (status) => {
    const { providers } = get();
    if (providers.length === 0) return false;

    let index = -1;
    if (status.state === "ready") {
      index = providers.findIndex((provider) => provider.id === status.id);
    } else if (providers.length === 1) {
      index = 0;
    }
    if (index < 0) return false;

    const next = providers.slice();
    const current = next[index];
    if (current) {
      next[index] = { ...current, status };
      set({ providers: next });
    }
    return true;
  },

  setHelperState: (helperState) => set({ helperState }),

  applySettings: (settings) => set({ settings }),

  setLastSeq: (seq) =>
    set((state) => (seq > state.lastSeq ? { lastSeq: seq } : { lastSeq: state.lastSeq })),

  setResyncing: (resyncing) => set({ resyncing }),
  setBootstrapped: (bootstrapped) => set({ bootstrapped }),
  setBootstrapError: (bootstrapError) => set({ bootstrapError }),

  reset: () => set({ ...DATA_DEFAULTS }),
}));

/** Resets the store to its initial state (used by tests). */
export function resetSessionStore(): void {
  useSessionStore.setState({ ...DATA_DEFAULTS });
}

// ----- selectors ---------------------------------------------------------------------

export const selectProviders = (state: SessionState): ProviderSnapshotDto[] => state.providers;

/** The primary provider is the first registered provider (registration order). */
export const selectPrimaryProvider = (state: SessionState): ProviderSnapshotDto | null =>
  state.providers[0] ?? null;

export const selectPrimaryProviderId = (state: SessionState): string | null =>
  state.providers[0]?.id ?? null;

/** Human-friendly provider name: display name when ready, provider id otherwise. */
export function providerDisplayName(provider: ProviderSnapshotDto): string {
  if (provider.status.state === "ready" && provider.status.name) {
    return provider.status.name;
  }
  return provider.id;
}

/** Version reported by a ready provider, if any. */
export function providerVersion(provider: ProviderSnapshotDto): string | null {
  if (provider.status.state === "ready" && provider.status.version) {
    return provider.status.version;
  }
  return null;
}
