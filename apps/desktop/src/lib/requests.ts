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

/**
 * Single-package upgrade to the candidate's available version. Uses the installed
 * scope (Unknown → any) and the current install defaults (`mode`,
 * `accept_package_agreements`, `skip_dependencies`) so a single upgrade matches the
 * `upgrade_all` batch behaviour (T3.2). Without settings the safe defaults apply
 * (`mode: "default"`, agreements/skip `false`).
 */
export function buildUpgradeRequest(
  candidate: Pick<UpgradeCandidateDto, "package" | "available_version" | "scope">,
  settings: Pick<SettingsDto, "install"> | null | undefined = null,
): UpgradeSubmitRequest {
  const defaults = settings?.install;
  return {
    action: "upgrade",
    package: candidate.package,
    version: candidate.available_version,
    scope: scopeInfoToRequestScope(candidate.scope),
    mode: defaults?.default_mode ?? "default",
    accept_package_agreements: defaults?.accept_package_agreements ?? false,
    skip_dependencies: defaults?.skip_dependencies ?? false,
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

/** Agreement kind reported by the provider (`AgreementKind`). */
export type AgreementKind = "package" | "source";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Accepts `details` as an object or as a JSON string; anything else is ignored. */
function parseErrorDetails(details: unknown): Record<string, unknown> | null {
  if (isRecord(details)) return details;
  if (typeof details === "string") {
    try {
      const parsed: unknown = JSON.parse(details);
      return isRecord(parsed) ? parsed : null;
    } catch {
      return null;
    }
  }
  return null;
}

/**
 * Which agreements a failed job requires, read from `JobErrorDto.details`:
 * `{ "agreements_required": { "kind": "package" | "source", "package": ..., "source_id": ... } }`.
 * Returns `null` for any other error code or malformed/missing details.
 */
export function agreementsKind(
  job: Pick<JobSnapshotDto, "error">,
): AgreementKind | null {
  const error = job.error;
  if (!error || error.code !== "agreements_required") return null;
  const details = parseErrorDetails(error.details);
  if (!details) return null;
  const inner = details["agreements_required"];
  if (!isRecord(inner)) return null;
  const kind = inner["kind"];
  return kind === "package" || kind === "source" ? kind : null;
}

/**
 * Whether the failed job can be retried by accepting package agreements:
 * `agreements_required` with `kind = "package"`, an install/upgrade action (uninstall
 * has no package agreements) and a target package. Source agreements need the
 * Sources flow (T5.1) and are never auto-accepted from a job card.
 */
export function canAgreementsRetry(
  job: Pick<JobSnapshotDto, "action" | "target" | "execution" | "error">,
  kind: AgreementKind | null = agreementsKind(job),
): boolean {
  return (
    kind === "package" &&
    job.error?.code === "agreements_required" &&
    job.target != null &&
    (job.action === "install" || job.action === "upgrade")
  );
}

export type AgreementsRetryRequest = InstallSubmitRequest | UpgradeSubmitRequest;

/**
 * Rebuilds the request for a retry that accepts package agreements:
 *  - `accept_package_agreements: true`, `skip_dependencies` and `mode` from settings;
 *  - `version: null` (latest available — the original version is not in the snapshot);
 *  - `scope`: `"machine"` when the failed job ran in the elevated lane (the original
 *    scope is not stored in the snapshot), otherwise `settings.install.default_scope`;
 *  - `install_location: null`.
 * Returns `null` for source agreements, uninstall jobs or jobs without a target.
 */
export function buildAgreementsRetryRequest(
  job: Pick<JobSnapshotDto, "action" | "target" | "execution" | "error">,
  settings: Pick<SettingsDto, "install"> | null | undefined,
): AgreementsRetryRequest | null {
  if (!canAgreementsRetry(job) || !job.target) return null;
  const defaults = settings?.install;
  const mode: InstallModeDto = defaults?.default_mode ?? "default";
  const skipDependencies = defaults?.skip_dependencies ?? false;
  const scope: InstallScopeDto =
    job.execution === "elevated" ? "machine" : (defaults?.default_scope ?? "any");
  switch (job.action) {
    case "install":
      return {
        action: "install",
        package: job.target,
        version: null,
        scope,
        mode,
        install_location: null,
        accept_package_agreements: true,
        skip_dependencies: skipDependencies,
      };
    case "upgrade":
      return {
        action: "upgrade",
        package: job.target,
        version: null,
        scope,
        mode,
        accept_package_agreements: true,
        skip_dependencies: skipDependencies,
      };
    default:
      return null;
  }
}
