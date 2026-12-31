import { describe, expect, it } from "vitest";
import {
  formatVersion,
  isLocalWingetRecord,
  isUnknownVersion,
  packageKey,
  sortVersionsNewestFirst,
} from "./format";

describe("version formatting", () => {
  it("treats Unknown / blank versions as unknown", () => {
    expect(isUnknownVersion("Unknown")).toBe(true);
    expect(isUnknownVersion(" unknown ")).toBe(true);
    expect(isUnknownVersion("")).toBe(true);
    expect(isUnknownVersion("   ")).toBe(true);
    expect(isUnknownVersion(null)).toBe(true);
    expect(isUnknownVersion(undefined)).toBe(true);
    expect(isUnknownVersion("1.2.3")).toBe(false);
    expect(isUnknownVersion("< 2025.2.2")).toBe(false);
  });

  it("formats unknown versions with the supplied label and keeps real versions", () => {
    expect(formatVersion("Unknown", "версия неизвестна")).toBe("версия неизвестна");
    expect(formatVersion("", "—")).toBe("—");
    expect(formatVersion("2.56.1.2", "версия неизвестна")).toBe("2.56.1.2");
    expect(formatVersion("< 2025.2.2", "—")).toBe("< 2025.2.2");
  });

  it("sorts versions newest-first regardless of the provider order", () => {
    expect(sortVersionsNewestFirst(["2.24.1.2", "2.56.1.2", "2.9.0", "2.104.0"])).toEqual([
      "2.104.0",
      "2.56.1.2",
      "2.24.1.2",
      "2.9.0",
    ]);
    expect(sortVersionsNewestFirst(["2.56.1.2", "2.55.0.5", "2.56.0"])).toEqual([
      "2.56.1.2",
      "2.56.0",
      "2.55.0.5",
    ]);
    const original = ["1.0", "2.0"];
    sortVersionsNewestFirst(original);
    expect(original).toEqual(["1.0", "2.0"]);
  });
});

describe("local winget records", () => {
  it("detects winget ARP/MSIX records without a source", () => {
    expect(isLocalWingetRecord({ provider: "winget", source: null })).toBe(true);
    expect(isLocalWingetRecord({ provider: "winget", source: "" })).toBe(true);
    expect(isLocalWingetRecord({ provider: "winget", source: undefined })).toBe(true);
    expect(isLocalWingetRecord({ provider: "winget", source: "winget" })).toBe(false);
    expect(isLocalWingetRecord({ provider: "winget", source: "msstore" })).toBe(false);
    // Only winget synthesises ARP/MSIX ids; other providers' sourceless refs are not local records.
    expect(isLocalWingetRecord({ provider: "fake", source: null })).toBe(false);
  });

  it("keeps long ARP ids intact in package keys", () => {
    const id = "ARP\\Machine\\X64\\Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.44.35211_is1";
    expect(packageKey({ provider: "winget", id, source: null })).toBe(
      `winget:${id.toLowerCase()}@`,
    );
  });
});
