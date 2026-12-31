// Shared mutation hooks. They keep the Zustand jobs store and session store in sync
// with command results so the UI reacts immediately, without waiting for the
// corresponding `app://event` envelope (which still arrives and is deduplicated by
// revision / seq).

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { HelperStateDto, JobSnapshotDto, SettingsDto, SubmitRequestDto } from "../bindings";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import { IpcError, api } from "./ipc";
import { queryKeys } from "./queryClient";
import { buildAgreementsRetryRequest, buildElevatedRetryRequest } from "./requests";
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

/**
 * Re-submits a failed job as a NEW machine-scope job handled by the elevated helper
 * (`buildElevatedRetryRequest` rebuilds the request from job action/target + current
 * install defaults). Never calls `retry_job` (the original failure is not retryable).
 */
export function useElevatedRetry() {
  const settings = useSessionStore((state) => state.settings);
  return useMutation({
    mutationFn: async (job: JobSnapshotDto) => {
      const request = buildElevatedRetryRequest(job, settings);
      if (!request) {
        throw new IpcError({
          code: "invalid_request",
          message: "Elevated retry is not applicable to this job",
          retryable: false,
          details: null,
        });
      }
      return api.submitJob(request);
    },
    onSuccess: (result) => {
      const jobs = useJobsStore.getState();
      jobs.upsertJob(result.job);
      if (result.batch) jobs.upsertBatch(result.batch);
    },
  });
}

/**
 * Re-submits a failed job with package agreements accepted (`buildAgreementsRetryRequest`
 * rebuilds an install/upgrade request with `accept_package_agreements: true` from the
 * job action/target + current install defaults). Never calls `retry_job` (the original
 * `agreements_required` failure is not retryable).
 */
export function useAgreementsRetry() {
  const settings = useSessionStore((state) => state.settings);
  return useMutation({
    mutationFn: async (job: JobSnapshotDto) => {
      const request = buildAgreementsRetryRequest(job, settings);
      if (!request) {
        throw new IpcError({
          code: "invalid_request",
          message: "Agreements retry is not applicable to this job",
          retryable: false,
          details: null,
        });
      }
      return api.submitJob(request);
    },
    onSuccess: (result) => {
      const jobs = useJobsStore.getState();
      jobs.upsertJob(result.job);
      if (result.batch) jobs.upsertBatch(result.batch);
    },
  });
}

function applyHelperState(state: HelperStateDto): void {
  useSessionStore.getState().setHelperState(state);
}

/** Stops the elevated helper (no-op when it is inactive; `conflict` while a job runs). */
export function useHelperStopMutation() {
  return useMutation({
    mutationFn: () => api.helperStop(),
    onSuccess: applyHelperState,
  });
}

/** Stops the elevated helper; the next machine job launches it again (new UAC prompt). */
export function useHelperRestartMutation() {
  return useMutation({
    mutationFn: () => api.helperRestart(),
    onSuccess: applyHelperState,
  });
}

/**
 * Re-reads installed packages and upgrades bypassing the backend cache (used after
 * `helper_lost`, when the interrupted install might have partially completed) and
 * invalidates both query families.
 */
export function useRefreshCatalogLists() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (provider: string | null) => {
      const [installed, upgrades] = await Promise.all([
        api.listInstalled({ provider, force: true }),
        api.listUpgrades({ provider, force: true }),
      ]);
      return { installed, upgrades };
    },
    onSuccess: ({ installed, upgrades }, provider) => {
      queryClient.setQueryData(queryKeys.installed(provider), installed);
      queryClient.setQueryData(queryKeys.upgrades(provider), upgrades);
      void queryClient.invalidateQueries({ queryKey: ["installed"] });
      void queryClient.invalidateQueries({ queryKey: ["upgrades"] });
    },
  });
}
