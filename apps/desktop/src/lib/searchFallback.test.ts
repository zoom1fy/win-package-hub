import { describe, expect, it } from "vitest";
import {
  cyrillicLayoutToLatin,
  searchFallbackQueries,
  transliterateCyrillic,
} from "./searchFallback";

describe("searchFallback", () => {
  it("translates Russian keyboard layout back to QWERTY", () => {
    expect(cyrillicLayoutToLatin("пше")).toBe("git");
    expect(cyrillicLayoutToLatin("ыеуфь")).toBe("steam");
    expect(cyrillicLayoutToLatin("7зип")).toBe("7pbg");
    expect(cyrillicLayoutToLatin("git")).toBe("git");
  });

  it("transliterates Russian words to Latin", () => {
    expect(transliterateCyrillic("телеграм")).toBe("telegram");
    expect(transliterateCyrillic("гит")).toBe("git");
    expect(transliterateCyrillic("7зип")).toBe("7zip");
    expect(transliterateCyrillic("яндекс")).toBe("yandeks");
  });

  it("returns no fallbacks for Latin queries", () => {
    expect(searchFallbackQueries("git")).toEqual([]);
    expect(searchFallbackQueries("steam")).toEqual([]);
  });

  it("maps common Russian software names to canonical catalog names first", () => {
    const steam = searchFallbackQueries("  СТИМ ");
    expect(steam[0]).toEqual({ text: "steam", kind: "alias" });
    expect(steam.map((candidate) => candidate.text)).toEqual(["steam", "stim", "cnbv"]);

    expect(searchFallbackQueries("хром")[0]).toEqual({ text: "chrome", kind: "alias" });
    expect(searchFallbackQueries("яндекс")[0]).toEqual({ text: "yandex", kind: "alias" });
    expect(searchFallbackQueries("7зип")[0]).toEqual({ text: "7zip", kind: "alias" });
    // Alias and transliteration may coincide: the duplicate is emitted once.
    expect(searchFallbackQueries("7зип").filter((c) => c.text === "7zip")).toHaveLength(1);
  });

  it("offers transliteration and layout alternatives for non-aliased Cyrillic", () => {
    expect(searchFallbackQueries("пше")).toEqual([
      { text: "pshe", kind: "translit" },
      { text: "git", kind: "layout" },
    ]);
    expect(searchFallbackQueries("гит")).toEqual([
      { text: "git", kind: "translit" },
      { text: "ubn", kind: "layout" },
    ]);
  });
});
