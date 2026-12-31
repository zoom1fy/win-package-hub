// Shared mutation hooks. They keep the Zustand jobs store and session store in sync
// with command results so the UI reacts immediately, without waiting for the
// corresponding `app://event` envelope (which still arrives and is deduplicated by
// revision / seq).

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { SettingsDto, SubmitRequestDto } from "../bindings";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import { api } from "./ipc";
import { queryKeys } from "./queryClient";
import { applyTheme } from "./theme";
import { setLocale } from "./i18n";

/** Submits a job (install/uninstall/upgrade/upgrade_all) and records the result. */
export function useSubmitJobMutation() {
  return useMutation({
    mutationFn: (request: SubmitRequestDto) => api.submitJob(request),
    onSuccess: (result) => {
      const jobs = useJobsStore.getState();
      jobs.upsertJob(result.job);
      if (result.batch) jobs.upsertBatch(result.batch);
    },
  });
}

export function useCancelJobMutation() {
  return useMutation({
    mutationFn: (jobId: string) => api.cancelJob(jobId),
    onSuccess: (job) => {
      useJobsStore.getState().upsertJob(job);
    },
  });
}

export function useCancelBatchMutation() {
  return useMutation({
    mutationFn: (batchId: string) => api.cancelBatch(batchId),
    onSuccess: (batch) => {
      useJobsStore.getState().upsertBatch(batch);
    },
  });
}

export function useRetryJobMutation() {
  return useMutation({
    mutationFn: (jobId: string) => api.retryJob(jobId),
    onSuccess: (result) => {
      const jobs = useJobsStore.getState();
      jobs.upsertJob(result.job);
      if (result.batch) jobs.upsertBatch(result.batch);
    },
  });
}

/**
 * Runs the provider health check. The returned status is applied immediately; the
 * backend also emits `provider_status_changed` (deduplicated by the session store).
 */
export function useRefreshProviderStatusMutation() {
  return useMutation({
    mutationFn: (providerId: string) => api.refreshProviderStatus(providerId),
    onSuccess: (status) => {
      useSessionStore.getState().setProviderStatus(status);
    },
  });
}

/** Saves the full settings document and applies it locally. */
export function useUpdateSettingsMutation() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (settings: SettingsDto) => api.updateSettings(settings),
    onSuccess: (saved) => {
      useSessionStore.getState().applySettings(saved);
      applyTheme(saved.ui.theme);
      setLocale(saved.ui.language);
      queryClient.setQueryData(queryKeys.settings(), saved);
    },
  });
}

/** Bypasses the backend cache for the installed list and updates the query cache. */
export function useForceRefreshInstalled() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (provider: string | null) => api.listInstalled({ provider, force: true }),
    onSuccess: (data, provider) => {
      queryClient.setQueryData(queryKeys.installed(provider), data);
    },
  });
}

/** Bypasses the backend cache for the upgrades list and updates the query cache. */
export function useForceRefreshUpgrades() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (provider: string | null) => api.listUpgrades({ provider, force: true }),
    onSuccess: (data, provider) => {
      queryClient.setQueryData(queryKeys.upgrades(provider), data);
    },
  });
}
