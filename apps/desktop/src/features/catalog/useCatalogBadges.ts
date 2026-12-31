import { useMemo } from "react";
import { useInstalled, useUpgrades } from "../../lib/queries";
import { buildBadgeIndex } from "./catalogIndex";

/**
 * Installed + upgrades queries shared by Discover badges, the sidebar counter and
 * catalog pages. Both queries use the same cache keys everywhere, so TanStack Query
 * deduplicates them. They run in the background and never block search results.
 */
export function useCatalogBadges(providerId: string | null, enabled: boolean) {
  const installedQuery = useInstalled(providerId, enabled);
  const upgradesQuery = useUpgrades(providerId, enabled);
  const index = useMemo(
    () => buildBadgeIndex(installedQuery.data, upgradesQuery.data),
    [installedQuery.data, upgradesQuery.data],
  );
  return { index, installedQuery, upgradesQuery };
}

export type CatalogBadgesResult = ReturnType<typeof useCatalogBadges>;
