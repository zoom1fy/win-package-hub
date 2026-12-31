import { describe, expect, it, vi } from "vitest";
import { applyTheme, getThemePreference, resolveTheme } from "./theme";

function stubMatchMedia(initialDark: boolean) {
  const listeners = new Set<(event: MediaQueryListEvent) => void>();
  let matches = initialDark;
  const mql = {
    get matches() {
      return matches;
    },
    media: "(prefers-color-scheme: dark)",
    addEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.add(listener);
    },
    removeEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.delete(listener);
    },
  } as unknown as MediaQueryList;
  const matchMedia = vi.fn(() => mql);
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: matchMedia,
  });
  return {
    matchMedia,
    setDark(value: boolean) {
      matches = value;
      for (const listener of listeners) {
        listener({ matches: value } as MediaQueryListEvent);
      }
    },
  };
}

describe("theme application", () => {
  it("applies explicit light/dark themes to <html data-theme>", () => {
    expect(applyTheme("dark")).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.style.colorScheme).toBe("dark");
    expect(getThemePreference()).toBe("dark");

    expect(applyTheme("light")).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(document.documentElement.style.colorScheme).toBe("light");
  });

  it("resolves system theme from prefers-color-scheme and follows changes", () => {
    const media = stubMatchMedia(true);
    expect(resolveTheme("system")).toBe("dark");
    expect(applyTheme("system")).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(media.matchMedia).toHaveBeenCalledWith("(prefers-color-scheme: dark)");

    media.setDark(false);
    expect(document.documentElement.dataset.theme).toBe("light");

    media.setDark(true);
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("ignores system changes while an explicit theme is selected", () => {
    const media = stubMatchMedia(false);
    applyTheme("light");
    media.setDark(true);
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(getThemePreference()).toBe("light");
  });

  it("falls back to light when matchMedia is unavailable", () => {
    Object.defineProperty(window, "matchMedia", { writable: true, configurable: true, value: undefined });
    expect(applyTheme("system")).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
  });
});
