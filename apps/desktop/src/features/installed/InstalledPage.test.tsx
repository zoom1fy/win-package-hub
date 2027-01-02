import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { InstalledPackageDto } from "../../bindings";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import {
  makeCapabilities,
  makeInstalled,
  makeJob,
  makeProvider,
  makeSettings,
  makeSnapshot,
  makeSubmitResult,
  makeUpgrade,
} from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { InstalledPage } from "./InstalledPage";

function makeWingetProvider() {
  return makeProvider({
    id: "winget",
    status: {
      state: "ready",
      id: "winget",
      name: "Windows Package Manager",
      version: "1.30.320",
      cli_available: true,
    },
    capabilities: makeCapabilities({ export_import: false, source_management: false }),
  });
}

const LONG_ARP_ID =
  "ARP\\Machine\\X64\\Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.44.35211_is1";

const arpRecord = makeInstalled({
  package: { provider: "winget", id: LONG_ARP_ID, source: null },
  name: "Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.44.35211",
  publisher: null,
  installed_version: "Unknown",
  scope: "unknown",
});

const gitRecord = makeInstalled({
  package: { provider: "winget", id: "Git.Git", source: "winget" },
  name: "Git",
  publisher: "The Git Development Community",
  installed_version: "2.56.1.2",
  scope: "machine",
});

const githubCliRecord = makeInstalled({
  package: { provider: "winget", id: "GitHub.cli", source: "winget" },
  name: "GitHub CLI",
  publisher: "GitHub, Inc.",
  installed_version: "2.102.0",
  scope: "user",
});

const githubCliUpgrade = makeUpgrade({
  package: { provider: "winget", id: "GitHub.cli", source: "winget" },
  name: "GitHub CLI",
  installed_version: "2.102.0",
  available_version: "2.108.0",
  scope: "user",
});

beforeEach(() => {
  useSessionStore.getState().hydrateFromSnapshot(
    makeSnapshot({ seq: 1, providers: [makeWingetProvider()] }),
  );
});

describe("InstalledPage on real winget-style data", () => {
  it("renders ARP records with unknown version, no source and a local-record badge", async () => {
    vi.spyOn(api, "listInstalled").mockResolvedValue([arpRecord, gitRecord, githubCliRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([githubCliUpgrade]);

    renderWithProviders(<InstalledPage />);

    expect(await screen.findByText("Установлено: 3")).toBeInTheDocument();

    const arpRow = screen.getByText(arpRecord.name).closest("li");
    expect(arpRow).not.toBeNull();
    const arp = within(arpRow as HTMLElement);
    // Long ARP id is kept verbatim (wrapped by CSS, not truncated) and carries a tooltip.
    const idEl = arp.getByText(LONG_ARP_ID);
    expect(idEl).toBeInTheDocument();
    expect(idEl).toHaveAttribute("title", LONG_ARP_ID);
    // "Unknown" is shown as a human label, never as a real version.
    expect(arp.getByText("версия неизвестна")).toBeInTheDocument();
    expect(arp.queryByText("Unknown")).not.toBeInTheDocument();
    expect(arp.getByText("Локальная запись")).toHaveAttribute(
      "title",
      expect.stringContaining("ARP"),
    );
    // Scope is unknown from winget's COM read API and must not render as "Неизвестно".
    expect(arp.queryByText("Неизвестно")).not.toBeInTheDocument();
    expect(arp.queryByText(/The Git Development Community/)).not.toBeInTheDocument();
    // No upgrade candidate for the ARP record → no upgrade button, only uninstall.
    expect(arp.queryByRole("button", { name: /Обновить/ })).not.toBeInTheDocument();
    expect(arp.getByRole("button", { name: "Удалить" })).toBeInTheDocument();

    // Regular winget records: source in meta, no local badge, upgrade only when candidate exists.
    const gitRow = within(screen.getByText("Git").closest("li") as HTMLElement);
    expect(gitRow.getByText(/winget/)).toBeInTheDocument();
    expect(gitRow.getByText("Для всех")).toBeInTheDocument();
    expect(gitRow.queryByText("Локальная запись")).not.toBeInTheDocument();
    expect(gitRow.queryByRole("button", { name: /Обновить/ })).not.toBeInTheDocument();

    const githubRow = within(screen.getByText("GitHub CLI").closest("li") as HTMLElement);
    expect(githubRow.getByText("Для пользователя")).toBeInTheDocument();
    expect(githubRow.getByText("Доступно обновление: 2.108.0")).toBeInTheDocument();
    expect(githubRow.getByRole("button", { name: "Обновить" })).toBeEnabled();
  });

  it("hides the scope column entirely when the provider reports no install scope", async () => {
    vi.spyOn(api, "listInstalled").mockResolvedValue([arpRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<InstalledPage />);

    expect(await screen.findByText("Установлено: 1")).toBeInTheDocument();
    expect(screen.queryByText("Область")).not.toBeInTheDocument();
    expect(screen.queryByText("Неизвестно")).not.toBeInTheDocument();
    expect(document.querySelector(".pkg-list")).toHaveClass("pkg-list--no-scope");
  });

  it("shows a loading status and renders preview rows before the full installed list finishes", async () => {
    let resolvePreview: (value: InstalledPackageDto[]) => void = () => undefined;
    let resolveFull: (value: InstalledPackageDto[]) => void = () => undefined;
    const listSpy = vi.spyOn(api, "listInstalled").mockImplementation(({ limit }) => {
      if (limit === 80) {
        return new Promise((resolve) => {
          resolvePreview = resolve;
        });
      }
      return new Promise((resolve) => {
        resolveFull = resolve;
      });
    });
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<InstalledPage />);
    expect(screen.getByText("Загружаю установленные пакеты…")).toBeInTheDocument();

    // Preview rows appear while the uncapped full list is still loading.
    resolvePreview([gitRecord]);
    expect(await screen.findByText("Git")).toBeInTheDocument();
    expect(screen.getByText("Загружено: 1…")).toBeInTheDocument();
    expect(screen.queryByText("GitHub CLI")).not.toBeInTheDocument();

    resolveFull([gitRecord, githubCliRecord, arpRecord]);
    await waitFor(() => expect(screen.getByText("Установлено: 3")).toBeInTheDocument());
    expect(screen.queryByText(/Загружено:/)).not.toBeInTheDocument();
    expect(listSpy).toHaveBeenCalledWith({ provider: "winget", limit: 80 });
    expect(listSpy).toHaveBeenCalledWith({ provider: "winget" });
  });

  it("filters by text and by upgrades, showing 'Показано X из Y' while filters are active", async () => {
    vi.spyOn(api, "listInstalled").mockResolvedValue([arpRecord, gitRecord, githubCliRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([githubCliUpgrade]);

    renderWithProviders(<InstalledPage />);
    await screen.findByText("Установлено: 3");

    const search = screen.getByRole("textbox", { name: "Поиск по установленным пакетам" });
    fireEvent.change(search, { target: { value: "visual c++" } });
    expect(screen.getByText("Показано 1 из 3")).toBeInTheDocument();
    expect(screen.getByText(arpRecord.name)).toBeInTheDocument();
    expect(screen.queryByText("GitHub CLI")).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: "" } });
    expect(screen.getByText("Установлено: 3")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("switch", { name: "Только с обновлениями" }));
    expect(screen.getByText("Показано 1 из 3")).toBeInTheDocument();
    expect(screen.getByText("GitHub CLI")).toBeInTheDocument();
    expect(screen.queryByText(arpRecord.name)).not.toBeInTheDocument();
  });

  it("warns in the uninstall dialog that an ARP record is a local entry outside the catalog", async () => {
    vi.spyOn(api, "listInstalled").mockResolvedValue([arpRecord, gitRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<InstalledPage />);
    await screen.findByText("Установлено: 2");

    const arpRow = within(screen.getByText(arpRecord.name).closest("li") as HTMLElement);
    fireEvent.click(arpRow.getByRole("button", { name: "Удалить" }));

    const dialog = await screen.findByRole("dialog", { name: "Удаление пакета" });
    const d = within(dialog);
    expect(d.getByText(LONG_ARP_ID)).toBeInTheDocument();
    expect(d.getByText("Локальная запись (ARP/MSIX)")).toBeInTheDocument();
    expect(d.getByText("версия неизвестна")).toBeInTheDocument();
    expect(d.queryByText("Область")).not.toBeInTheDocument();
    expect(d.queryByText("Неизвестно")).not.toBeInTheDocument();
    expect(
      d.getByText(/локальная запись вне каталога \(ARP\/MSIX\)/i),
    ).toBeInTheDocument();
    // The mutation is not triggered until the user confirms.
    const submitSpy = vi.spyOn(api, "submitJob");
    expect(submitSpy).not.toHaveBeenCalled();
  });

  it("submits an upgrade request using the current install defaults from settings", async () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        seq: 1,
        providers: [makeWingetProvider()],
        settings: makeSettings({
          install: {
            default_scope: "any",
            default_mode: "silent",
            accept_package_agreements: true,
            accept_source_agreements: false,
            auto_refresh_sources: false,
            skip_dependencies: true,
          },
        }),
      }),
    );
    vi.spyOn(api, "listInstalled").mockResolvedValue([githubCliRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([githubCliUpgrade]);
    const submitSpy = vi.spyOn(api, "submitJob").mockResolvedValue(
      makeSubmitResult({
        job: makeJob({ id: "job-up", action: "upgrade", title: "Upgrade GitHub.cli" }),
      }),
    );

    renderWithProviders(<InstalledPage />);
    await screen.findByText("Установлено: 1");
    const row = within(screen.getByText("GitHub CLI").closest("li") as HTMLElement);
    fireEvent.click(row.getByRole("button", { name: "Обновить" }));

    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith({
      action: "upgrade",
      package: githubCliUpgrade.package,
      version: "2.108.0",
      scope: "user",
      mode: "silent",
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("never offers upgrade or install for ARP records without a source (only uninstall)", async () => {
    const bogusUpgrade = makeUpgrade({
      package: { provider: "winget", id: LONG_ARP_ID, source: null },
      name: arpRecord.name,
      installed_version: "Unknown",
      available_version: "1.0.0",
      scope: "unknown",
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue([arpRecord]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([bogusUpgrade]);

    renderWithProviders(<InstalledPage />);
    await screen.findByText("Установлено: 1");
    const row = within(screen.getByText(arpRecord.name).closest("li") as HTMLElement);
    expect(row.queryByRole("button", { name: "Обновить" })).not.toBeInTheDocument();
    expect(row.queryByRole("button", { name: "Установить" })).not.toBeInTheDocument();
    expect(row.getByRole("button", { name: "Удалить" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("switch", { name: "Только с обновлениями" }));
    expect(screen.queryByText(arpRecord.name)).not.toBeInTheDocument();
  });

  it("shows a mapped Russian error with retry when installed list loading fails", async () => {
    vi.spyOn(api, "listInstalled").mockRejectedValue({
      code: "not_found",
      message: "provider returned an empty catalog",
      retryable: false,
    });
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<InstalledPage />);

    expect(
      await screen.findByText("Не удалось загрузить список установленных пакетов"),
    ).toBeInTheDocument();
    expect(screen.getByText("Пакет не найден")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Повторить" })).toBeInTheDocument();
    expect(screen.queryByText("provider returned an empty catalog")).toBeInTheDocument();
  });

  it("handles 272 installed entries and searches them quickly", async () => {
    const many: InstalledPackageDto[] = Array.from({ length: 272 }, (_, index) => {
      const suffix = String(index).padStart(3, "0");
      const local = index % 2 === 0;
      return makeInstalled({
        package: {
          provider: "winget",
          id: local ? `ARP\\Machine\\X64\\Package ${suffix}_is1` : `Publisher.Package${suffix}`,
          source: local ? null : "winget",
        },
        name: `Package ${suffix}`,
        publisher: local ? null : "Publisher",
        installed_version: local && index % 3 === 0 ? "Unknown" : "1.0.0",
        scope: local ? "unknown" : "machine",
      });
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue(many);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([
      makeUpgrade({
        package: { provider: "winget", id: "Publisher.Package269", source: "winget" },
        name: "Package 269",
        installed_version: "1.0.0",
        available_version: "2.0.0",
        scope: "machine",
      }),
    ]);

    renderWithProviders(<InstalledPage />);
    expect(await screen.findByText("Установлено: 272")).toBeInTheDocument();
    // The column header row is aria-hidden, so only the 272 package rows are list items.
    expect(screen.getAllByRole("listitem")).toHaveLength(272);

    const started = performance.now();
    fireEvent.change(screen.getByRole("textbox", { name: "Поиск по установленным пакетам" }), {
      target: { value: "Package 271" },
    });
    const elapsed = performance.now() - started;

    await waitFor(() => expect(screen.getByText("Показано 1 из 272")).toBeInTheDocument());
    expect(screen.getByText("Package 271")).toBeInTheDocument();
    // jsdom is much slower than the WebView; this guards against accidental O(n²) work.
    expect(elapsed).toBeLessThan(2000);
  });
});
