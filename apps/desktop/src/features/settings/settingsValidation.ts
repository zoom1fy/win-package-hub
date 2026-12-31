// Client-side validation of the editable numeric settings (mirrors the backend
// ranges from `wingui_runtime::settings`; the backend remains the source of truth).

import type { SettingsDto } from "../../bindings";
import type { Translator } from "../../lib/i18n";

export const HISTORY_LIMITS = {
  retentionDays: { min: 1, max: 3650 },
  logRetentionDays: { min: 1, max: 3650 },
  maxEntries: { min: 100, max: 1_000_000 },
} as const;

export interface SettingsValidation {
  retentionDays: string | null;
  logRetentionDays: string | null;
  maxEntries: string | null;
  valid: boolean;
}

function rangeError(value: number, min: number, max: number, t: Translator): string | null {
  if (!Number.isFinite(value) || !Number.isInteger(value) || value < min || value > max) {
    return t("settings.validation.range", { min, max });
  }
  return null;
}

/** Validates the editable numeric constraints of a settings draft. */
export function validateSettingsDraft(draft: SettingsDto, t: Translator): SettingsValidation {
  const retentionDays = rangeError(
    draft.history.retention_days,
    HISTORY_LIMITS.retentionDays.min,
    HISTORY_LIMITS.retentionDays.max,
    t,
  );
  const logRetentionDays = rangeError(
    draft.history.log_retention_days,
    HISTORY_LIMITS.logRetentionDays.min,
    HISTORY_LIMITS.logRetentionDays.max,
    t,
  );
  const maxEntries = rangeError(
    draft.history.max_entries,
    HISTORY_LIMITS.maxEntries.min,
    HISTORY_LIMITS.maxEntries.max,
    t,
  );
  return {
    retentionDays,
    logRetentionDays,
    maxEntries,
    valid: !retentionDays && !logRetentionDays && !maxEntries,
  };
}
