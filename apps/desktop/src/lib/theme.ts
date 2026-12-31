// Theme application: maps `system | light | dark` settings onto `data-theme` on the
// root element. `system` tracks `prefers-color-scheme` changes.

import type { ThemeDto } from "../bindings";

export type ResolvedTheme = "light" | "dark";

let preference: ThemeDto = "system";
let mediaQuery: MediaQueryList | null = null;
let mediaListenerAttached = false;

function getMediaQuery(): MediaQueryList | null {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return null;
  try {
    return window.matchMedia("(prefers-color-scheme: dark)");
  } catch {
    return null;
  }
}

export function resolveTheme(pref: ThemeDto): ResolvedTheme {
  if (pref === "light" || pref === "dark") return pref;
  return getMediaQuery()?.matches ? "dark" : "light";
}

function onSystemThemeChange(): void {
  if (preference === "system") applyResolved();
}

function applyResolved(): ResolvedTheme {
  const resolved = resolveTheme(preference);
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.style.colorScheme = resolved;
  }
  return resolved;
}

/** Applies a theme preference and returns the resolved theme. */
export function applyTheme(pref: ThemeDto): ResolvedTheme {
  preference = pref;
  if (!mediaListenerAttached) {
    const query = getMediaQuery();
    if (query && typeof query.addEventListener === "function") {
      query.addEventListener("change", onSystemThemeChange);
      mediaQuery = query;
      mediaListenerAttached = true;
    }
  }
  return applyResolved();
}

export function getThemePreference(): ThemeDto {
  return preference;
}

/** Detaches the media listener and resets module state (tests only). */
export function resetThemeForTests(): void {
  if (mediaQuery && typeof mediaQuery.removeEventListener === "function") {
    mediaQuery.removeEventListener("change", onSystemThemeChange);
  }
  mediaQuery = null;
  mediaListenerAttached = false;
  preference = "system";
}
