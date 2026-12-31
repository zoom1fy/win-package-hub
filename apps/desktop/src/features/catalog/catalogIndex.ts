// Lookup indexes over the cached installed/upgrades lists so Discover results and
// details can show "Установлено" / "Есть обновление" badges without extra requests.

import type { InstalledPackageDto, PackageRefDto, UpgradeCandidateDto } from "../../bindings";
import { packageKey } from "../../lib/format";

export interface CatalogBadgeIndex {
  findInstalled(pkg: PackageRefDto): InstalledPackageDto | null;
  findUpgrade(pkg: PackageRefDto): UpgradeCandidateDto | null;
}

/** Key without the source: `provider:id` (case-insensitive id). */
function looseKey(ref: PackageRefDto): string {
  return `${ref.provider}:${ref.id.toLowerCase()}`;
}

export function buildBadgeIndex(
  installed: readonly InstalledPackageDto[] | undefined,
  upgrades: readonly UpgradeCandidateDto[] | undefined,
): CatalogBadgeIndex {
  const installedByKey = new Map<string, InstalledPackageDto>();
  const installedByLooseKey = new Map<string, InstalledPackageDto>();
  for (const item of installed ?? []) {
    installedByKey.set(packageKey(item.package), item);
    const loose = looseKey(item.package);
    if (!installedByLooseKey.has(loose)) installedByLooseKey.set(loose, item);
  }

  const upgradesByKey = new Map<string, UpgradeCandidateDto>();
  const upgradesByLooseKey = new Map<string, UpgradeCandidateDto>();
  for (const item of upgrades ?? []) {
    upgradesByKey.set(packageKey(item.package), item);
    const loose = looseKey(item.package);
    if (!upgradesByLooseKey.has(loose)) upgradesByLooseKey.set(loose, item);
  }

  return {
    findInstalled: (pkg) =>
      installedByKey.get(packageKey(pkg)) ?? installedByLooseKey.get(looseKey(pkg)) ?? null,
    findUpgrade: (pkg) =>
      upgradesByKey.get(packageKey(pkg)) ?? upgradesByLooseKey.get(looseKey(pkg)) ?? null,
  };
}

export const EMPTY_BADGE_INDEX: CatalogBadgeIndex = buildBadgeIndex(undefined, undefined);
