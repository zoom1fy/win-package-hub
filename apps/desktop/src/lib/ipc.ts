// Typed wrappers around the generated Tauri bindings.
//
// Every command in `bindings.ts` resolves to a discriminated union
// `{ status: "ok", data } | { status: "error", error: ApiError }` and never throws a
// typed error. This module turns the error branch into a thrown `IpcError` so that
// TanStack Query mutations/queries and the UI error mapping (`lib/errors.ts`) have a
// single error shape to work with.

import { commands } from "../bindings";
import type {
  ApiError,
  AppSnapshotDto,
  DiagnosticsDto,
  ExportDiagnosticsResultDto,
  FrontendErrorDto,
  HelperStateDto,
  HistoryPageDto,
  HistoryQueryDto,
  InstalledPackageDto,
  JobSnapshotDto,
  BatchSnapshotDto,
  ListInstalledRequestDto,
  ListUpgradesRequestDto,
  PackageDetailsDto,
  PackageRefDto,
  ProviderStatusDto,
  SearchRequestDto,
  SearchResultDto,
  SettingsDto,
  SourceInfoDto,
  SubmitRequestDto,
  SubmitResultDto,
  UpgradeCandidateDto,
  Value,
} from "../bindings";

export type ApiResult<T> = { status: "ok"; data: T } | { status: "error"; error: ApiError };

/** Infrastructure-level failure that never reached the Rust command (e.g. IPC down). */
export const IPC_FAILURE_CODE = "ipc_failure";

/**
 * Normalised error thrown by every `api.*` call. `code` is the stable machine-readable
 * `ApiError.code`; UI maps `code` to text and never parses `message`.
 */
export class IpcError extends Error {
  readonly code: string;
  readonly retryable: boolean;
  readonly details: Value | null;

  constructor(error: ApiError) {
    super(error.message || error.code);
    this.name = "IpcError";
    this.code = error.code;
    this.retryable = error.retryable;
    this.details = error.details ?? null;
  }

  toApiError(): ApiError {
    return {
      code: this.code,
      message: this.message,
      retryable: this.retryable,
      details: this.details,
    };
  }

  static fromUnknown(cause: unknown): IpcError {
    if (cause instanceof IpcError) return cause;
    if (isApiError(cause)) return new IpcError(cause);
    const message =
      cause instanceof Error
        ? cause.message
        : typeof cause === "string"
          ? cause
          : "unexpected IPC failure";
    return new IpcError({ code: IPC_FAILURE_CODE, message, retryable: false, details: null });
  }
}

/** Runtime guard for objects shaped like `ApiError` (also matches `JobErrorDto`). */
export function isApiError(value: unknown): value is ApiError {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.code === "string" &&
    typeof candidate.message === "string" &&
    typeof candidate.retryable === "boolean"
  );
}

/** Awaits a bindings call and returns `data`, throwing `IpcError` on the error branch. */
export async function unwrap<T>(pending: Promise<ApiResult<T>>): Promise<T> {
  let result: ApiResult<T>;
  try {
    result = await pending;
  } catch (cause) {
    throw IpcError.fromUnknown(cause);
  }
  if (result.status === "error") {
    throw new IpcError(result.error);
  }
  return result.data;
}

/** All backend commands as promise-returning functions that throw `IpcError`. */
export const api = {
  appSnapshot: (): Promise<AppSnapshotDto> => unwrap(commands.appSnapshot()),
  uiReady: (): Promise<null> => unwrap(commands.uiReady()),
  getSettings: (): Promise<SettingsDto> => unwrap(commands.getSettings()),
  updateSettings: (settings: SettingsDto): Promise<SettingsDto> =>
    unwrap(commands.updateSettings(settings)),
  searchPackages: (req: SearchRequestDto): Promise<SearchResultDto> =>
    unwrap(commands.searchPackages(req)),
  getPackageDetails: (provider: string, pkg: PackageRefDto): Promise<PackageDetailsDto> =>
    unwrap(commands.getPackageDetails(provider, pkg)),
  listInstalled: (req: ListInstalledRequestDto): Promise<InstalledPackageDto[]> =>
    unwrap(commands.listInstalled(req)),
  listUpgrades: (req: ListUpgradesRequestDto): Promise<UpgradeCandidateDto[]> =>
    unwrap(commands.listUpgrades(req)),
  listSources: (provider: string): Promise<SourceInfoDto[]> =>
    unwrap(commands.listSources(provider)),
  refreshProviderStatus: (provider: string): Promise<ProviderStatusDto> =>
    unwrap(commands.refreshProviderStatus(provider)),
  helperStop: (): Promise<HelperStateDto> => unwrap(commands.helperStop()),
  helperRestart: (): Promise<HelperStateDto> => unwrap(commands.helperRestart()),
  submitJob: (req: SubmitRequestDto): Promise<SubmitResultDto> => unwrap(commands.submitJob(req)),
  cancelJob: (jobId: string): Promise<JobSnapshotDto> => unwrap(commands.cancelJob(jobId)),
  cancelBatch: (batchId: string): Promise<BatchSnapshotDto> => unwrap(commands.cancelBatch(batchId)),
  retryJob: (jobId: string): Promise<SubmitResultDto> => unwrap(commands.retryJob(jobId)),
  listJobs: (): Promise<JobSnapshotDto[]> => unwrap(commands.listJobs()),
  getJob: (jobId: string): Promise<JobSnapshotDto> => unwrap(commands.getJob(jobId)),
  listBatches: (): Promise<BatchSnapshotDto[]> => unwrap(commands.listBatches()),
  getBatch: (batchId: string): Promise<BatchSnapshotDto> => unwrap(commands.getBatch(batchId)),
  listHistory: (query: HistoryQueryDto): Promise<HistoryPageDto> =>
    unwrap(commands.listHistory(query)),
  getJobLog: (jobId: string, tailBytes: number | null): Promise<string> =>
    unwrap(commands.getJobLog(jobId, tailBytes)),
  getDiagnostics: (): Promise<DiagnosticsDto> => unwrap(commands.getDiagnostics()),
  exportDiagnostics: (): Promise<ExportDiagnosticsResultDto> =>
    unwrap(commands.exportDiagnostics()),
  openLogsFolder: (): Promise<null> => unwrap(commands.openLogsFolder()),
  reportFrontendError: (payload: FrontendErrorDto): Promise<null> =>
    unwrap(commands.reportFrontendError(payload)),
};

export type Api = typeof api;
