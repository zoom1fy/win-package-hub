// Pure builders for `SubmitRequestDto` values. Keeping them in one place makes the
// mapping explicit and testable (and easy to adjust for real winget in T3.3).

import type {
  InstalledPackageDto,
  InstallModeDto,
  InstallScopeDto,
  InstallScopeInfoDto,
  JobSnapshotDto,
  PackageRefDto,
  SettingsDto,
  SubmitRequestDto,
  UpgradeCandidateDto,
} from "../bindings";

export type InstallSubmitRequest = Extract<SubmitRequestDto, { action: "install" }>;
export type UninstallSubmitRequest = Extract<SubmitRequestDto, { action: "uninstall" }>;
export type UpgradeSubmitRequest = Extract<SubmitRequestDto, { action: "upgrade" }>;
export type UpgradeAllSubmitRequest = Extract<SubmitRequestDto, { action: "upgrade_all" }>;

/** Maps the scope reported for an installed package to a request scope. */
export function scopeInfoToRequestScope(scope: InstallScopeInfoDto): InstallScopeDto {
  switch (scope) {
    case "user":
      return "user";
    case "machine":
      return "machine";
    case "unknown":
      return "any";
  }
}

export interface InstallRequestInput {
  package: PackageRefDto;
  version?: string | null;
  scope: InstallScopeDto;
  mode: InstallModeDto;
  installLocation?: string | null;
  acceptPackageAgreements: boolean;
  skipDependencies: boolean;
}

export function buildInstallRequest(input: InstallRequestInput): InstallSubmitRequest {
  return {
    action: "install",
    package: input.package,
    version: input.version ?? null,
    scope: input.scope,
    mode: input.mode,
    install_location: input.installLocation ?? null,
    accept_package_agreements: input.acceptPackageAgreements,
    skip_dependencies: input.skipDependencies,
  };
}

/**
 * Uninstall uses the scope reported for the installed package and `default` mode:
 * the user already confirmed the operation in a dialog.
 */
export function buildUninstallRequest(pkg: InstalledPackageDto): UninstallSubmitRequest {
  return {
    action: "uninstall",
    package: pkg.package,
    scope: scopeInfoToRequestScope(pkg.scope),
    mode: "default",
  };
}

export interface UpgradeBuildOptions {
  mode?: InstallModeDto;
  acceptPackageAgreements?: boolean;
  skipDependencies?: boolean;
}

/**
 * Single-package upgrade to the candidate's available version. Uses the installed
 * scope and silent mode; agreements are never accepted implicitly.
 */
export function buildUpgradeRequest(
  candidate: Pick<UpgradeCandidateDto, "package" | "available_version" | "scope">,
  options: UpgradeBuildOptions = {},
): UpgradeSubmitRequest {
  return {
    action: "upgrade",
    package: candidate.package,
    version: candidate.available_version,
    scope: scopeInfoToRequestScope(candidate.scope),
    mode: options.mode ?? "silent",
    accept_package_agreements: options.acceptPackageAgreements ?? false,
    skip_dependencies: options.skipDependencies ?? false,
  };
}

/** `upgrade_all` batch: `targets: null` upgrades every available package. */
export function buildUpgradeAllRequest(
  provider: string,
  targets: PackageRefDto[] | null,
): UpgradeAllSubmitRequest {
  return { action: "upgrade_all", provider, targets };
}

/** Requests that can be re-submitted through the elevated helper (machine scope). */
export type ElevatedRetryRequest =
  | InstallSubmitRequest
  | UninstallSubmitRequest
  | UpgradeSubmitRequest;

/**
 * Whether a failed job is eligible for an elevated re-submit:
 *  - local job that failed with `requires_elevation` → new machine-scope job;
 *  - elevated job whose UAC prompt was declined (`helper_uac_declined`) → new machine job
 *    (the next machine job launches the helper and shows UAC again).
 * All other failures (including elevated `requires_elevation`, which is a policy/scope
 * problem) are not retried this way.
 */
export function canElevatedRetry(
  job: Pick<JobSnapshotDto, "action" | "target" | "execution" | "error">,
): boolean {
  if (!job.target) return false;
  if (job.action !== "install" && job.action !== "uninstall" && job.action !== "upgrade") {
    return false;
  }
  if (job.execution === "elevated") {
    return job.error?.code === "helper_uac_declined";
  }
  return job.error?.code === "requires_elevation";
}

/**
 * Reconstructs a machine-scope `SubmitRequestDto` for an elevated retry. The original
 * request is not part of `JobSnapshotDto`, so the request is rebuilt from the job's
 * action/target plus the current installation defaults from settings:
 *  - `mode` = `settings.install.default_mode` (fallback `"default"`);
 *  - `accept_package_agreements` / `skip_dependencies` from settings (fallback `false`);
 *  - `version: null` (latest available / the candidate's current upgrade target);
 *  - `install_location: null`.
 * Returns `null` when the job is not eligible or has no target package.
 */
export function buildElevatedRetryRequest(
  job: Pick<JobSnapshotDto, "action" | "target" | "execution" | "error">,
  settings: Pick<SettingsDto, "install"> | null | undefined,
): ElevatedRetryRequest | null {
  if (!canElevatedRetry(job)) return null;
  const target = job.target;
  if (!target) return null;

  const defaults = settings?.install;
  const mode: InstallModeDto = defaults?.default_mode ?? "default";
  const acceptPackageAgreements = defaults?.accept_package_agreements ?? false;
  const skipDependencies = defaults?.skip_dependencies ?? false;

  switch (job.action) {
    case "install":
      return {
        action: "install",
        package: target,
        version: null,
        scope: "machine",
        mode,
        install_location: null,
        accept_package_agreements: acceptPackageAgreements,
        skip_dependencies: skipDependencies,
      };
    case "uninstall":
      return {
        action: "uninstall",
        package: target,
        scope: "machine",
        mode,
      };
    case "upgrade":
      return {
        action: "upgrade",
        package: target,
        version: null,
        scope: "machine",
        mode,
        accept_package_agreements: acceptPackageAgreements,
        skip_dependencies: skipDependencies,
      };
    default:
      return null;
  }
}
