import { describe, expect, it } from "vitest";
import {
  describeError,
  describeProviderReason,
  describeProviderReasonHint,
} from "./errors";

const PROVIDER_REASON_CODES = [
  "winmd_missing",
  "app_installer_missing",
  "com_activation_failed",
  "worker_unavailable",
  "worker_failed",
  "sources_unavailable",
  "no_usable_sources",
  "version_unavailable",
  "timeout",
] as const;

describe("provider status reasons", () => {
  it.each(PROVIDER_REASON_CODES)("localises %s with an actionable hint", (reason) => {
    const text = describeProviderReason(reason);
    const hint = describeProviderReasonHint(reason);
    expect(text).not.toBe(reason);
    expect(text).toMatch(/[А-Яа-яЁё]/);
    expect(hint).toBeTruthy();
    expect(hint).toMatch(/[А-Яа-яЁё]/);
  });

  it("gives concrete guidance for winmd_missing, app_installer_missing and no_usable_sources", () => {
    expect(describeProviderReason("winmd_missing")).toContain("winmd");
    expect(describeProviderReasonHint("winmd_missing")).toMatch(/wingui\.exe/);
    expect(describeProviderReasonHint("winmd_missing")).toMatch(/Переустановите|пересоберите/);

    expect(describeProviderReason("app_installer_missing")).toBe(
      "App Installer (winget) не установлен или не зарегистрирован.",
    );
    expect(describeProviderReasonHint("app_installer_missing")).toMatch(/App Installer/);

    expect(describeProviderReason("no_usable_sources")).toBe("Нет доступных источников пакетов.");
    expect(describeProviderReasonHint("no_usable_sources")).toMatch(/источник/);
  });

  it("falls back to the raw code for unknown reasons", () => {
    expect(describeProviderReason("something_new")).toBe("something_new");
    expect(describeProviderReasonHint("something_new")).toBeNull();
  });
});

describe("describeError", () => {
  it.each(["not_found", "invalid_request", "timeout"] as const)(
    "maps %s to Russian text without parsing the message",
    (code) => {
      const info = describeError({ code, message: "raw english diagnostic", retryable: false });
      expect(info.code).toBe(code);
      expect(info.title).toMatch(/[А-Яа-яЁё]/);
      expect(info.title).not.toBe(code);
      expect(info.diagnostic).toBe("raw english diagnostic");
    },
  );

  it("gives hints for not_found and invalid_request", () => {
    const notFound = describeError({ code: "not_found", message: "missing", retryable: false });
    expect(notFound.title).toBe("Пакет не найден");
    expect(notFound.hint).toBeTruthy();
    const invalid = describeError({ code: "invalid_request", message: "bad", retryable: false });
    expect(invalid.title).toBe("Некорректный запрос");
    expect(invalid.hint).toBeTruthy();
  });

  it("marks requires_elevation as elevation-required and non-retryable", () => {
    const info = describeError({ code: "requires_elevation", message: "uac", retryable: false });
    expect(info.elevationRequired).toBe(true);
    expect(info.retryable).toBe(false);
  });
});
