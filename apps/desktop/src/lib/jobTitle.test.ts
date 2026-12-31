import { beforeEach, describe, expect, it } from "vitest";
import { fakeRef } from "../test/fixtures";
import { setLocale, translate, type Translator } from "./i18n";
import { jobPhaseLabel } from "./jobLabels";
import { formatJobTitle, jobTargetLabel, stripJobTitlePrefix } from "./jobTitle";

const t: Translator = (key, params) => translate("ru", key, params);

beforeEach(() => {
  setLocale("ru");
});

describe("formatJobTitle", () => {
  it("localizes package actions using target.id", () => {
    expect(
      formatJobTitle({
        action: "install",
        target: fakeRef("Mozilla.Firefox"),
        title: "Install Mozilla.Firefox",
      }),
    ).toBe("Установка Mozilla.Firefox");
    expect(
      formatJobTitle({
        action: "uninstall",
        target: fakeRef("7zip.7zip"),
        title: "Uninstall 7zip.7zip",
      }),
    ).toBe("Удаление 7zip.7zip");
    expect(
      formatJobTitle({
        action: "upgrade",
        target: fakeRef("Git.Git"),
        title: "Upgrade Git.Git",
      }),
    ).toBe("Обновление Git.Git");
    expect(
      formatJobTitle({
        action: "pin",
        target: fakeRef("Git.Git"),
        title: "Pin Git.Git",
      }),
    ).toBe("Закрепление Git.Git");
  });

  it("prefers target.id over the persisted English title", () => {
    expect(
      formatJobTitle({
        action: "uninstall",
        target: fakeRef("7zip.7zip"),
        title: "Uninstall Git.Git",
      }),
    ).toBe("Удаление 7zip.7zip");
  });

  it("strips the English runtime prefix when there is no target", () => {
    expect(formatJobTitle({ action: "install", target: null, title: "Install Git.Git" })).toBe(
      "Установка Git.Git",
    );
    expect(
      formatJobTitle({ action: "uninstall", target: undefined, title: "Uninstall 7zip" }),
    ).toBe("Удаление 7zip");
    expect(formatJobTitle({ action: "upgrade", target: null, title: "Upgrade Git.Git" })).toBe(
      "Обновление Git.Git",
    );
    expect(formatJobTitle({ action: "pin", target: null, title: "Pin Git.Git" })).toBe(
      "Закрепление Git.Git",
    );
  });

  it("keeps custom titles without a known prefix as-is and falls back to the action label", () => {
    expect(
      formatJobTitle({ action: "install", target: null, title: "My custom task" }),
    ).toBe("My custom task");
    expect(formatJobTitle({ action: "uninstall", target: null, title: "Custom uninstall" })).toBe(
      "Custom uninstall",
    );
    expect(formatJobTitle({ action: "install", target: null, title: "   " })).toBe("Установка");
    expect(formatJobTitle({ action: "upgrade", target: null, title: "" })).toBe("Обновление");
  });

  it("uses action-wide Russian titles for export/import/refresh_sources", () => {
    expect(
      formatJobTitle({ action: "export", target: null, title: "Export Git.Git" }),
    ).toBe("Экспорт пакетов");
    expect(
      formatJobTitle({ action: "import", target: null, title: "Import Git.Git" }),
    ).toBe("Импорт пакетов");
    expect(
      formatJobTitle({ action: "refresh_sources", target: null, title: "Refresh sources" }),
    ).toBe("Обновление источников");
  });
});

describe("jobTargetLabel", () => {
  it("uses target.id, then the stripped English tail, then the Russian title", () => {
    expect(
      jobTargetLabel({
        action: "install",
        target: fakeRef("Git.Git"),
        title: "Install Git.Git",
      }),
    ).toBe("Git.Git");
    expect(jobTargetLabel({ action: "uninstall", target: null, title: "Uninstall 7zip" })).toBe(
      "7zip",
    );
    expect(
      jobTargetLabel({ action: "refresh_sources", target: null, title: "Refresh sources" }),
    ).toBe("Обновление источников");
  });
});

describe("stripJobTitlePrefix", () => {
  it("recognizes every English runtime prefix case-insensitively", () => {
    expect(stripJobTitlePrefix("Install Git.Git")).toBe("Git.Git");
    expect(stripJobTitlePrefix("uninstall 7zip")).toBe("7zip");
    expect(stripJobTitlePrefix("Upgrade Firefox")).toBe("Firefox");
    expect(stripJobTitlePrefix("Pin Git.Git")).toBe("Git.Git");
    expect(stripJobTitlePrefix("Export packages")).toBe("packages");
    expect(stripJobTitlePrefix("Import packages")).toBe("packages");
    expect(stripJobTitlePrefix("Refresh sources winget")).toBe("winget");
    expect(stripJobTitlePrefix("Refresh sources")).toBeNull();
    expect(stripJobTitlePrefix("Custom task")).toBeNull();
  });
});

describe("jobPhaseLabel", () => {
  it("labels installing/finalizing according to the job action", () => {
    expect(jobPhaseLabel(t, "preparing", "install")).toBe("Подготовка");
    expect(jobPhaseLabel(t, "downloading", "uninstall")).toBe("Загрузка");
    expect(jobPhaseLabel(t, "installing", "install")).toBe("Установка");
    expect(jobPhaseLabel(t, "installing", "uninstall")).toBe("Удаление");
    expect(jobPhaseLabel(t, "installing", "upgrade")).toBe("Обновление");
    expect(jobPhaseLabel(t, "installing", "pin")).toBe("Выполнение");
    expect(jobPhaseLabel(t, "installing", "refresh_sources")).toBe("Выполнение");
    expect(jobPhaseLabel(t, "installing", null)).toBe("Выполнение");
    expect(jobPhaseLabel(t, "installing")).toBe("Выполнение");
    expect(jobPhaseLabel(t, "finalizing", "install")).toBe("Завершение установки");
    expect(jobPhaseLabel(t, "finalizing", "uninstall")).toBe("Завершение удаления");
    expect(jobPhaseLabel(t, "finalizing", "upgrade")).toBe("Завершение обновления");
    expect(jobPhaseLabel(t, "finalizing", "export")).toBe("Завершение");
    expect(jobPhaseLabel(t, null, "install")).toBeNull();
    expect(jobPhaseLabel(t, undefined, "uninstall")).toBeNull();
  });
});
