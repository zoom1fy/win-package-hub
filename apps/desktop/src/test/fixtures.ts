// Shared test fixtures modelled on the FakeProvider demo data.

import type {
  AppSnapshotDto,
  BatchSnapshotDto,
  CapabilitiesDto,
  EventEnvelopeDto,
  InstalledPackageDto,
  JobSnapshotDto,
  PackageDetailsDto,
  PackageRefDto,
  PackageSummaryDto,
  ProviderSnapshotDto,
  ProviderStatusDto,
  SearchResultDto,
  SettingsDto,
  SourceInfoDto,
  SubmitResultDto,
  UpgradeCandidateDto,
} from "../bindings";

export function makeCapabilities(overrides: Partial<CapabilitiesDto> = {}): CapabilitiesDto {
  return {
    search: true,
    details: true,
    install: true,
    uninstall: true,
    upgrade: true,
    pinning: true,
    export_import: true,
    source_management: true,
    rich_progress: true,
    ...overrides,
  };
}

export const FAKE_READY_STATUS: ProviderStatusDto = {
  state: "ready",
  id: "fake",
  name: "Fake Provider",
  version: "1.0.0",
  cli_available: true,
};

export function makeProvider(overrides: Partial<ProviderSnapshotDto> = {}): ProviderSnapshotDto {
  return {
    id: "fake",
    status: FAKE_READY_STATUS,
    capabilities: makeCapabilities(),
    ...overrides,
  };
}

export function makeSettings(overrides: Partial<SettingsDto> = {}): SettingsDto {
  return {
    schema_version: 1,
    install: {
      default_scope: "any",
      default_mode: "default",
      accept_package_agreements: false,
      accept_source_agreements: false,
      auto_refresh_sources: false,
      skip_dependencies: false,
      ...overrides.install,
    },
    ui: {
      theme: "system",
      language: "ru",
      close_to_tray: true,
      notifications: true,
      ...overrides.ui,
    },
    history: {
      retention_days: 90,
      max_entries: 10_000,
      log_retention_days: 30,
      ...overrides.history,
    },
    advanced: {
      log_level: "info",
      ...overrides.advanced,
    },
  };
}

export function makeSnapshot(overrides: Partial<AppSnapshotDto> = {}): AppSnapshotDto {
  return {
    seq: 0,
    providers: [makeProvider()],
    active_jobs: [],
    batches: [],
    helper_state: { state: "inactive" },
    settings: makeSettings(),
    ...overrides,
  };
}

export function fakeRef(id: string, source: string | null = null, provider = "fake"): PackageRefDto {
  return { provider, id, source };
}

export function makeJob(overrides: Partial<JobSnapshotDto> = {}): JobSnapshotDto {
  const action = overrides.action ?? "install";
  const target = overrides.target !== undefined ? overrides.target : fakeRef("Git.Git");
  const title =
    overrides.title ??
    `${action === "install" ? "Install" : action === "uninstall" ? "Uninstall" : "Upgrade"} ${target?.id ?? "package"}`;
  return {
    id: "job-1",
    provider: "fake",
    action,
    target,
    title,
    state: "queued",
    progress: { updated_at: "2026-12-31T10:00:00Z" },
    execution: "local",
    revision: 1,
    created_at: "2026-12-31T10:00:00Z",
    ...overrides,
  };
}

export function makeBatch(overrides: Partial<BatchSnapshotDto> = {}): BatchSnapshotDto {
  return {
    id: "batch-1",
    kind: "upgrade_all",
    provider: "fake",
    job_ids: ["job-1"],
    state: "running",
    total: 1,
    done: 0,
    succeeded: 0,
    failed: 0,
    cancelled: 0,
    created_at: "2026-12-31T10:00:00Z",
    revision: 1,
    ...overrides,
  };
}

export function makeSummary(overrides: Partial<PackageSummaryDto> = {}): PackageSummaryDto {
  const packageRef = overrides.package ?? fakeRef("Git.Git");
  return {
    package: packageRef,
    name: "Git",
    publisher: "The Git Development Community",
    latest_version: "2.47.1",
    summary: "Distributed version control system",
    ...overrides,
  };
}

export function makeDetails(overrides: Partial<PackageDetailsDto> = {}): PackageDetailsDto {
  const packageRef = overrides.package ?? fakeRef("Git.Git");
  return {
    package: packageRef,
    name: "Git",
    publisher: "The Git Development Community",
    description: "Git is a free and open source distributed version control system.",
    homepage: "https://git-scm.com",
    license: "GPL-2.0",
    latest_version: "2.47.1",
    versions: ["2.45.0", "2.46.0", "2.47.0", "2.47.1"],
    installer_types: ["exe"],
    tags: ["git", "vcs", "cli"],
    ...overrides,
  };
}

export function makeInstalled(overrides: Partial<InstalledPackageDto> = {}): InstalledPackageDto {
  return {
    package: fakeRef("Git.Git"),
    name: "Git",
    publisher: "The Git Development Community",
    installed_version: "2.46.0",
    scope: "user",
    ...overrides,
  };
}

export function makeUpgrade(overrides: Partial<UpgradeCandidateDto> = {}): UpgradeCandidateDto {
  return {
    package: fakeRef("Git.Git"),
    name: "Git",
    publisher: "The Git Development Community",
    installed_version: "2.46.0",
    available_version: "2.47.1",
    scope: "user",
    ...overrides,
  };
}

export function makeSource(overrides: Partial<SourceInfoDto> = {}): SourceInfoDto {
  return {
    id: "fake",
    name: "fake",
    type: "fake",
    argument: null,
    explicit: false,
    ...overrides,
  };
}

export function makeSearchResult(overrides: Partial<SearchResultDto> = {}): SearchResultDto {
  return { hits: [], truncated: false, ...overrides };
}

export function makeSubmitResult(overrides: Partial<SubmitResultDto> = {}): SubmitResultDto {
  return { job: makeJob(), batch: null, deduplicated: false, ...overrides };
}

export function makeEnvelope(seq: number, event: EventEnvelopeDto["event"]): EventEnvelopeDto {
  return { seq, event };
}
