import { describe, expect, it } from "vitest";
import {
  describeCodeOnly,
  describeError,
  describeHelperCode,
  describeProviderReason,
  describeProviderReasonHint,
} from "./errors";

const HELPER_CODES = [
  "helper_uac_declined",
  "helper_not_found",
  "helper_launch_failed",
  "helper_connect_timeout",
  "helper_handshake_failed",
  "helper_version_mismatch",
  "helper_protocol_error",
  "helper_timeout",
  "helper_busy",
  "helper_invalid_request",
  "helper_lost",
] as const;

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
    expect(describeProviderReasonHint("winmd_missing")).toMatch(/win-package-hub\.exe/);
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
    expect(info.title).toBe("Нужны права администратора");
    expect(info.hint).toMatch(/от имени администратора/);
    expect(info.hint).toMatch(/повышением прав/);
  });

  it.each(HELPER_CODES)("maps %s to Russian title and hint", (code) => {
    const info = describeError({ code, message: "raw diagnostic", retryable: false });
    expect(info.code).toBe(code);
    expect(info.title).not.toBe(code);
    expect(info.title).toMatch(/[А-Яа-яЁё]/);
    expect(info.title).not.toBe("Неизвестная ошибка");
    expect(info.hint).toBeTruthy();
    expect(info.hint).toMatch(/[А-Яа-яЁё]/);
    expect(info.diagnostic).toBe("raw diagnostic");
  });

  it("gives concrete hints for retryable and non-retryable helper codes", () => {
    const uac = describeCodeOnly("helper_uac_declined");
    expect(uac.title).toContain("UAC");
    expect(uac.hint).toMatch(/правами администратора/);
    expect(describeCodeOnly("helper_not_found").hint).toMatch(/win-package-hub-helper\.exe/);
    expect(describeCodeOnly("helper_version_mismatch").hint).toMatch(/Перезапустите|переустановите/);
    expect(describeCodeOnly("helper_busy", true).retryable).toBe(true);
    expect(describeCodeOnly("helper_connect_timeout", true).retryable).toBe(true);
    expect(describeCodeOnly("helper_lost").hint).toMatch(/установленные пакеты/);
    expect(describeCodeOnly("helper_invalid_request").title).not.toBe("Некорректный запрос");
  });

  it("maps conflict and interrupted.helper_lost", () => {
    const conflict = describeError({ code: "conflict", message: "busy", retryable: false });
    expect(conflict.title).toBe("Конфликт с другой операцией");
    expect(conflict.hint).toBeTruthy();

    const lost = describeError({
      code: "interrupted.helper_lost",
      message: "pipe closed",
      retryable: false,
    });
    expect(lost.title).toBe("Задача прервана");
    expect(lost.hint).toMatch(/повышенными правами/);
    expect(lost.hint).toMatch(/Связь с помощником/);
    expect(lost.diagnostic).toBe("pipe closed");
  });

  it("describes helper unavailable codes with human hints and a generic fallback", () => {
    for (const code of HELPER_CODES) {
      const info = describeHelperCode(code);
      expect(info.title).not.toBe("Помощник недоступен");
      expect(info.title).toMatch(/[А-Яа-яЁё]/);
      expect(info.hint).toMatch(/[А-Яа-яЁё]/);
    }
    expect(describeHelperCode("helper_uac_declined").hint).toContain("Запрос UAC был отклонён");
    expect(describeHelperCode("helper_not_found").hint).toMatch(/win-package-hub-helper\.exe/);
    expect(describeHelperCode("helper_version_mismatch").hint).toMatch(/[Вв]ерсия/);
    expect(describeHelperCode("helper_lost").hint).toMatch(/запустит помощника заново/);
    expect(describeHelperCode(null)).toEqual({
      title: "Помощник недоступен",
      hint: expect.stringMatching(/правами администратора/),
    });
    expect(describeHelperCode("something_new").title).toBe("Помощник недоступен");
  });
});
