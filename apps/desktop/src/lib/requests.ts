// Pure builders for `SubmitRequestDto` values. Keeping them in one place makes the
// mapping explicit and testable (and easy to adjust for real winget in T3.3).

import type {
  InstalledPackageDto,
  InstallModeDto,
  InstallScopeDto,
  InstallScopeInfoDto,
  PackageRefDto,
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
