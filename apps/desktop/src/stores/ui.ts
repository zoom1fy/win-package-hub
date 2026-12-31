// UI-only state: toasts, the Discover selection, Activity tab and the log viewer.
// Kept in Zustand so any page/component can drive it (for example the job dock).

import { create } from "zustand";
import type { PackageSummaryDto } from "../bindings";

export type ToastKind = "success" | "error" | "info";

export interface Toast {
  id: string;
  kind: ToastKind;
  title: string;
  description?: string;
}

export interface PushToastInput {
  kind: ToastKind;
  title: string;
  description?: string;
  /** Optional explicit id; when an existing toast has the same id it is replaced. */
  id?: string;
}

export type ActivityTab = "active" | "history";

const MAX_TOASTS = 5;

export interface UiState {
  toasts: Toast[];
  /** Package selected in the Discover master-detail view. */
  selectedPackage: PackageSummaryDto | null;
  activityTab: ActivityTab;
  /** Job whose log panel is currently open (only one polling log at a time). */
  expandedLogJobId: string | null;
  /** History row expanded to show details. */
  expandedHistoryJobId: string | null;
  /** `helper_lost` job ids whose global warning banner was dismissed. */
  dismissedHelperLostJobIds: string[];

  pushToast: (input: PushToastInput) => string;
  dismissToast: (id: string) => void;
  selectPackage: (pkg: PackageSummaryDto | null) => void;
  setActivityTab: (tab: ActivityTab) => void;
  toggleLog: (jobId: string) => void;
  openLog: (jobId: string) => void;
  closeLog: () => void;
  setExpandedHistoryJobId: (jobId: string | null) => void;
  dismissHelperLostBanner: (jobId: string) => void;
  reset: () => void;
}

let toastCounter = 0;

const DATA_DEFAULTS = {
  toasts: [] as Toast[],
  selectedPackage: null as PackageSummaryDto | null,
  activityTab: "active" as ActivityTab,
  expandedLogJobId: null as string | null,
  expandedHistoryJobId: null as string | null,
  dismissedHelperLostJobIds: [] as string[],
};

export const useUiStore = create<UiState>((set) => ({
  ...DATA_DEFAULTS,

  pushToast: (input) => {
    const id = input.id ?? `toast-${++toastCounter}`;
    const toast: Toast = {
      id,
      kind: input.kind,
      title: input.title,
      ...(input.description ? { description: input.description } : {}),
    };
    set((state) => ({
      toasts: [...state.toasts.filter((existing) => existing.id !== id), toast].slice(-MAX_TOASTS),
    }));
    return id;
  },

  dismissToast: (id) =>
    set((state) => ({ toasts: state.toasts.filter((toast) => toast.id !== id) })),

  selectPackage: (selectedPackage) => set({ selectedPackage }),
  setActivityTab: (activityTab) => set({ activityTab }),

  toggleLog: (jobId) =>
    set((state) => ({ expandedLogJobId: state.expandedLogJobId === jobId ? null : jobId })),
  openLog: (jobId) => set({ expandedLogJobId: jobId }),
  closeLog: () => set({ expandedLogJobId: null }),
  setExpandedHistoryJobId: (expandedHistoryJobId) => set({ expandedHistoryJobId }),

  dismissHelperLostBanner: (jobId) =>
    set((state) =>
      state.dismissedHelperLostJobIds.includes(jobId)
        ? state
        : { dismissedHelperLostJobIds: [...state.dismissedHelperLostJobIds, jobId] },
    ),

  reset: () => set({ ...DATA_DEFAULTS }),
}));

/** Resets the store to its initial state (used by tests). */
export function resetUiStore(): void {
  useUiStore.setState({ ...DATA_DEFAULTS });
}
