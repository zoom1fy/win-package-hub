// Fallback queries for Cyrillic search input.
//
// winget's catalog is mostly indexed by English names/ids, while the UI is Russian. A
// user who types "стим", "хром" or types a Latin query with the Russian keyboard layout
// active gets zero hits from winget. When the original query is empty, we retry with:
//   1. a curated Russian name mapped to its canonical catalog name ("стим" -> "steam");
//   2. a Latin transliteration ("телеграм" -> "telegram");
//   3. the same keys translated from ЙЦУКЕН to QWERTY ("пше" -> "git").

export type SearchFallbackKind = "alias" | "translit" | "layout";

export interface SearchFallbackCandidate {
  text: string;
  kind: SearchFallbackKind;
}

const CYRILLIC = /[а-яё]/i;

const EN_LAYOUT = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const RU_LAYOUT = "йцукенгшщзхъфывапролджэячсмитьбю";

const LAYOUT_MAP: ReadonlyMap<string, string> = new Map([
  ...[...RU_LAYOUT].map((letter, index) => [letter, EN_LAYOUT[index] ?? ""] as const),
  ["ё", "`"] as const,
]);

const TRANSLIT_MAP: Readonly<Record<string, string>> = {
  а: "a",
  б: "b",
  в: "v",
  г: "g",
  д: "d",
  е: "e",
  ё: "e",
  ж: "zh",
  з: "z",
  и: "i",
  й: "y",
  к: "k",
  л: "l",
  м: "m",
  н: "n",
  о: "o",
  п: "p",
  р: "r",
  с: "s",
  т: "t",
  у: "u",
  ф: "f",
  х: "h",
  ц: "ts",
  ч: "ch",
  ш: "sh",
  щ: "shch",
  ъ: "",
  ы: "y",
  ь: "",
  э: "e",
  ю: "yu",
  я: "ya",
};

/** Common Russian software names that do not transliterate to the catalog spelling. */
const RU_ALIASES: Readonly<Record<string, string>> = {
  стим: "steam",
  хром: "chrome",
  "гугл хром": "google chrome",
  телеграм: "telegram",
  тг: "telegram",
  ватсап: "whatsapp",
  ватсапп: "whatsapp",
  дискорд: "discord",
  спотифай: "spotify",
  опера: "opera",
  файрфокс: "firefox",
  фаерфокс: "firefox",
  фотошоп: "photoshop",
  ворд: "word",
  эксель: "excel",
  зум: "zoom",
  скайп: "skype",
  нотепад: "notepad",
  блокнот: "notepad",
  винрар: "winrar",
  "7зип": "7zip",
  яндекс: "yandex",
  "яндекс браузер": "yandex browser",
  калькулятор: "calculator",
};

function normalize(text: string): string {
  return text.trim().toLowerCase().replace(/\s+/g, " ");
}

/** Translates Cyrillic letters by US-QWERTY key positions: "пше" -> "git". */
export function cyrillicLayoutToLatin(text: string): string {
  return [...text.toLowerCase()]
    .map((char) => LAYOUT_MAP.get(char) ?? char)
    .join("");
}

/** Transliterates Cyrillic to Latin, keeping digits, spaces and Latin letters. */
export function transliterateCyrillic(text: string): string {
  return [...text.toLowerCase()]
    .map((char) => TRANSLIT_MAP[char] ?? char)
    .join("");
}

/**
 * Candidate retry queries for a Cyrillic query that returned no hits, in priority order
 * (curated alias first; transliteration and layout are scored against each other by the
 * caller because either one can produce unrelated substring matches).
 */
export function searchFallbackQueries(text: string): SearchFallbackCandidate[] {
  const normalized = normalize(text);
  if (!CYRILLIC.test(normalized)) return [];

  const seen = new Set<string>([normalized]);
  const candidates: SearchFallbackCandidate[] = [];
  const push = (value: string, kind: SearchFallbackKind) => {
    const candidate = normalize(value);
    if (!candidate || seen.has(candidate) || !/[a-z0-9]/i.test(candidate)) return;
    seen.add(candidate);
    candidates.push({ text: candidate, kind });
  };

  const alias = RU_ALIASES[normalized];
  if (alias) push(alias, "alias");
  push(transliterateCyrillic(normalized), "translit");
  push(cyrillicLayoutToLatin(normalized), "layout");
  return candidates;
}
