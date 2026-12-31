// Display-layer Russian titles for jobs. The persisted `job.title` stays the English
// runtime string (`Install Git.Git`, `Uninstall …`, `Upgrade …`); UI cards, history,
// toasts and OS notifications render the localized title/short subject derived from
// action/target/title instead.

import type { JobActionDto } from "../bindings";
import { t } from "./i18n";

export interface JobTitleInput {
  action: JobActionDto;
  target?: { id: string } | null;
  title: string;
}

const ENGLISH_TITLE_PREFIXES = [
  "Refresh sources",
  "Uninstall",
  "Install",
  "Upgrade",
  "Pin",
  "Export",
  "Import",
] as const;

/** Strips a leading English runtime verb (`Install `, `Uninstall `, ...) from a title. */
export function stripJobTitlePrefix(title: string): string | null {
  const trimmed = title.trim();
  const lower = trimmed.toLowerCase();
  for (const prefix of ENGLISH_TITLE_PREFIXES) {
    const expected = `${prefix.toLowerCase()} `;
    if (lower.startsWith(expected)) {
      const tail = trimmed.slice(expected.length).trim();
      if (tail.length > 0) return tail;
    }
  }
  return null;
}

function actionTitleVerb(action: JobActionDto): string {
  switch (action) {
    case "install":
      return t("job.action.install");
    case "uninstall":
      return t("job.action.uninstall");
    case "upgrade":
      return t("job.action.upgrade");
    case "pin":
      return t("job.action.pin");
    case "export":
      return t("job.title.export");
    case "import":
      return t("job.title.import");
    case "refresh_sources":
      return t("job.title.refresh_sources");
  }
}

/**
 * Russian display title of a job: «Установка Git.Git», «Удаление 7zip.7zip»,
 * «Экспорт пакетов», «Обновление источников», ...
 *
 * * install/uninstall/upgrade/pin — `<действие> <target.id>`, otherwise the tail of the
 *   English `title` (prefix stripped); a custom title without a known prefix is returned
 *   as-is, an empty one falls back to the action label;
 * * export/import/refresh_sources — action-wide Russian labels.
 */
export function formatJobTitle(job: JobTitleInput): string {
  if (job.action === "export") return actionTitleVerb("export");
  if (job.action === "import") return actionTitleVerb("import");
  if (job.action === "refresh_sources") return actionTitleVerb("refresh_sources");

  const rawTitle = job.title.trim();
  const targetId = job.target?.id?.trim() ?? "";
  const stripped = stripJobTitlePrefix(rawTitle);
  const actionLabel = actionTitleVerb(job.action);
  if (targetId) return `${actionLabel} ${targetId}`;
  if (stripped) return `${actionLabel} ${stripped}`;
  return rawTitle || actionLabel;
}

/**
 * Short subject for success toasts: `target.id`, the tail of an English title, or the
 * Russian display title as a fallback.
 */
export function jobTargetLabel(job: JobTitleInput): string {
  const targetId = job.target?.id?.trim() ?? "";
  if (targetId) return targetId;
  const stripped = stripJobTitlePrefix(job.title);
  if (stripped) return stripped;
  return formatJobTitle(job);
}
