// Formatting helpers (Russian locale, UTC timestamps from the backend).

const numberRu = new Intl.NumberFormat("ru-RU");

const BYTE_UNITS = ["Б", "КБ", "МБ", "ГБ", "ТБ"] as const;

/** Formats a byte count using binary units (1 КБ = 1024 Б). */
export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return "—";
  const abs = Math.abs(bytes);
  if (abs < 1024) return `${numberRu.format(Math.round(bytes))} Б`;
  let value = bytes;
  let unit = 0;
  while (Math.abs(value) >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = Math.abs(value) >= 100 ? 0 : 1;
  const formatted = new Intl.NumberFormat("ru-RU", {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(value);
  return `${formatted} ${BYTE_UNITS[unit]}`;
}

/** Formats a 0..1 fraction as a whole percent string. */
export function formatPercent(fraction: number | null | undefined): string {
  if (fraction == null || !Number.isFinite(fraction)) return "—";
  const clamped = Math.min(1, Math.max(0, fraction));
  return `${Math.round(clamped * 100)}%`;
}

function parseDate(value: string | null | undefined): Date | null {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
}

/** Formats an RFC 3339 timestamp as local `DD.MM.YYYY, HH:MM:SS`. */
export function formatDateTime(value: string | null | undefined): string {
  const date = parseDate(value);
  if (!date) return "—";
  return new Intl.DateTimeFormat("ru-RU", {
    day: "2-digit",
    month: "2-digit",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  }).format(date);
}

/** Formats an RFC 3339 timestamp as local `HH:MM:SS`. */
export function formatTime(value: string | null | undefined): string {
  const date = parseDate(value);
  if (!date) return "—";
  return new Intl.DateTimeFormat("ru-RU", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  }).format(date);
}

/** Short local date + time without seconds: `31.12.2026, 14:05`. */
export function formatShortDateTime(value: string | null | undefined): string {
  const date = parseDate(value);
  if (!date) return "—";
  return new Intl.DateTimeFormat("ru-RU", {
    day: "2-digit",
    month: "2-digit",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}

/** Formats a duration in milliseconds as `1 мин 05 с` / `12,4 с` / `350 мс`. */
export function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms < 0) return "—";
  if (ms < 1000) return `${Math.round(ms)} мс`;
  const totalSeconds = ms / 1000;
  if (totalSeconds < 60) {
    const digits = totalSeconds >= 10 ? 0 : 1;
    return `${new Intl.NumberFormat("ru-RU", { maximumFractionDigits: digits }).format(totalSeconds)} с`;
  }
  const totalWhole = Math.round(totalSeconds);
  const minutes = Math.floor(totalWhole / 60);
  const seconds = totalWhole % 60;
  if (minutes < 60) {
    return `${minutes} мин ${String(seconds).padStart(2, "0")} с`;
  }
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  return `${hours} ч ${restMinutes} мин`;
}

/** Duration between two RFC 3339 timestamps; `finishedAt` defaults to `now`. */
export function durationBetween(
  startedAt: string | null | undefined,
  finishedAt?: string | null,
  now: number = Date.now(),
): number | null {
  const start = parseDate(startedAt);
  if (!start) return null;
  const end = finishedAt ? parseDate(finishedAt) : new Date(now);
  if (!end) return null;
  return Math.max(0, end.getTime() - start.getTime());
}

const PLURAL_RULES: ReadonlyArray<readonly [one: string, few: string, many: string]> = [
  ["пакет", "пакета", "пакетов"],
  ["обновление", "обновления", "обновлений"],
  ["задача", "задачи", "задач"],
  ["запись", "записи", "записей"],
  ["символ", "символа", "символов"],
  ["день", "дня", "дней"],
];

/** Chooses the Russian plural form for `n`. */
export function pluralRu(n: number, one: string, few: string, many: string): string {
  const abs = Math.abs(Math.trunc(n)) % 100;
  const last = abs % 10;
  if (abs > 10 && abs < 20) return many;
  if (last === 1) return one;
  if (last >= 2 && last <= 4) return few;
  return many;
}

/** Convenience helper for common nouns: `countLabel(5, "пакет")` → `"5 пакетов"`. */
export function countLabel(n: number, noun: (typeof PLURAL_RULES)[number][0]): string {
  const rule = PLURAL_RULES.find((entry) => entry[0] === noun) ?? ["", "", ""];
  return `${numberRu.format(n)} ${pluralRu(n, rule[0], rule[1], rule[2])}`;
}

/** Builds a stable key for a package reference (`provider:id@source`). */
export function packageKey(ref: {
  provider: string;
  id: string;
  source?: string | null;
}): string {
  return `${ref.provider}:${ref.id.toLowerCase()}@${(ref.source ?? "").toLowerCase()}`;
}

/** Shortens a UUID/identifier for compact display: first 8 characters. */
export function shortId(id: string): string {
  return id.length > 8 ? id.slice(0, 8) : id;
}

/** First letter (grapheme-ish) of a package name for monogram placeholders. */
export function monogram(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return "?";
  const first = Array.from(trimmed)[0] ?? "?";
  return first.toUpperCase();
}

/** Formats an arbitrary diagnostic value as pretty JSON (for details blocks). */
export function prettyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2) ?? String(value);
  } catch {
    return String(value);
  }
}
