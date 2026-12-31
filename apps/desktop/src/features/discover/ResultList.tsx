import type { PackageSummaryDto } from "../../bindings";
import { Badge } from "../../components/Badge";
import { cx } from "../../lib/cx";
import { monogram, packageKey } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { jobActionLabel } from "../../lib/jobLabels";
import { selectActiveJobForPackage, useJobsStore } from "../../stores/jobs";
import type { CatalogBadgeIndex } from "../catalog/catalogIndex";

export interface ResultListProps {
  hits: PackageSummaryDto[];
  selectedKey: string | null;
  onSelect: (pkg: PackageSummaryDto) => void;
  badges: CatalogBadgeIndex;
}

function ResultRow({
  hit,
  selected,
  onSelect,
  badges,
}: {
  hit: PackageSummaryDto;
  selected: boolean;
  onSelect: (pkg: PackageSummaryDto) => void;
  badges: CatalogBadgeIndex;
}) {
  const t = useT();
  const installed = badges.findInstalled(hit.package);
  const upgrade = badges.findUpgrade(hit.package);
  const activeJob = useJobsStore((state) => selectActiveJobForPackage(state, hit.package));
  const meta = [hit.publisher, hit.latest_version].filter(Boolean).join(" · ");
  const source = hit.package.source;

  return (
    <li>
      <button
        type="button"
        className={cx("result-row", selected && "is-selected")}
        aria-pressed={selected}
        onClick={() => onSelect(hit)}
      >
        <span className="monogram" aria-hidden="true">
          {monogram(hit.name)}
        </span>
        <span className="result-row__body">
          <span className="result-row__top">
            <span className="result-row__name">{hit.name}</span>
            <span className="result-row__badges">
              {source ? (
                <Badge
                  tone={source === "msstore" ? "info" : "neutral"}
                  title={t("discover.sourceTitle", { source })}
                >
                  {source}
                </Badge>
              ) : null}
              {activeJob ? (
                <Badge tone="info" icon="clock">
                  {jobActionLabel(t, activeJob.action)}
                </Badge>
              ) : null}
              {upgrade ? (
                <Badge tone="warning" icon="arrow-up">
                  {t("discover.badge.upgrade")}
                </Badge>
              ) : null}
              {installed ? (
                <Badge tone="success" icon="check">
                  {t("discover.badge.installed")}
                </Badge>
              ) : null}
            </span>
          </span>
          <span className="result-row__id">{hit.package.id}</span>
          {meta ? <span className="result-row__meta">{meta}</span> : null}
        </span>
      </button>
    </li>
  );
}

/** Scrollable list of search hits (badges come from the cached installed/upgrades lists). */
export function ResultList({ hits, selectedKey, onSelect, badges }: ResultListProps) {
  return (
    <ul className="result-list">
      {hits.map((hit) => (
        <ResultRow
          key={packageKey(hit.package)}
          hit={hit}
          selected={selectedKey === packageKey(hit.package)}
          onSelect={onSelect}
          badges={badges}
        />
      ))}
    </ul>
  );
}
