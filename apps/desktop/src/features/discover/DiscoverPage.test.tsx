import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import {
  fakeRef,
  makeDetails,
  makeInstalled,
  makeProvider,
  makeSearchResult,
  makeSnapshot,
  makeSummary,
  makeUpgrade,
} from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { DiscoverPage } from "./DiscoverPage";
import { SEARCH_DEBOUNCE_MS } from "./DiscoverPage";

const git = makeSummary({
  package: fakeRef("Git.Git"),
  name: "Git",
  publisher: "The Git Development Community",
  latest_version: "2.47.1",
});

const firefox = makeSummary({
  package: fakeRef("Mozilla.Firefox"),
  name: "Mozilla Firefox",
  publisher: "Mozilla",
  latest_version: "134.0",
  summary: "Fast, private web browser",
});

beforeEach(() => {
  useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1, providers: [makeProvider()] }));
  useUiStore.setState({ selectedPackage: null });
});

describe("DiscoverPage", () => {
  it("debounces the query, calls searchPackages with the snapshot provider and renders hits with badges", async () => {
    const searchSpy = vi
      .spyOn(api, "searchPackages")
      .mockResolvedValue(makeSearchResult({ hits: [git, firefox], truncated: true }));
    const installedSpy = vi
      .spyOn(api, "listInstalled")
      .mockResolvedValue([makeInstalled({ package: fakeRef("Git.Git"), name: "Git" })]);
    const upgradesSpy = vi
      .spyOn(api, "listUpgrades")
      .mockResolvedValue([makeUpgrade({ package: fakeRef("Mozilla.Firefox"), name: "Mozilla Firefox" })]);

    renderWithProviders(<DiscoverPage />);

    const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });

    // One character is below the minimum: a hint is shown and nothing is requested.
    fireEvent.change(input, { target: { value: "g" } });
    expect(screen.getAllByText("Введите минимум 2 символа для поиска").length).toBeGreaterThan(0);
    await new Promise((resolve) => setTimeout(resolve, SEARCH_DEBOUNCE_MS + 60));
    expect(searchSpy).not.toHaveBeenCalled();

    // A valid query is debounced: no call immediately, one call after the delay.
    fireEvent.change(input, { target: { value: "git" } });
    expect(searchSpy).not.toHaveBeenCalled();
    await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "git", sources: null, limit: 50, exact_id: false },
    });

    expect(await screen.findByText("Git")).toBeInTheDocument();
    expect(screen.getByText("Mozilla Firefox")).toBeInTheDocument();
    expect(screen.getByText("Найдено: 2")).toBeInTheDocument();
    expect(screen.getByText("Показаны не все совпадения — уточните запрос")).toBeInTheDocument();

    // Badges come from the background installed/upgrades caches.
    await waitFor(() => expect(screen.getByText("Установлено")).toBeInTheDocument());
    expect(screen.getByText("Есть обновление")).toBeInTheDocument();
    expect(installedSpy).toHaveBeenCalledWith({ provider: "fake" });
    expect(upgradesSpy).toHaveBeenCalledWith({ provider: "fake" });
  });

  it("loads details for the selected package and opens the install dialog", async () => {
    vi.spyOn(api, "searchPackages").mockResolvedValue(makeSearchResult({ hits: [git, firefox] }));
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    const detailsSpy = vi
      .spyOn(api, "getPackageDetails")
      .mockResolvedValue(makeDetails({ package: firefox.package, name: "Mozilla Firefox" }));

    renderWithProviders(<DiscoverPage />);

    const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
    fireEvent.change(input, { target: { value: "moz" } });
    const row = await screen.findByRole("button", { name: /Mozilla Firefox/ }, { timeout: 2000 });
    fireEvent.click(row);

    await waitFor(() =>
      expect(detailsSpy).toHaveBeenCalledWith("fake", firefox.package),
    );
    expect(
      await screen.findByText("Git is a free and open source distributed version control system."),
    ).toBeInTheDocument();
    expect(screen.getByText("https://git-scm.com")).toBeInTheDocument();

    const installButton = screen.getByRole("button", { name: "Установить" });
    expect(installButton).toBeEnabled();
    fireEvent.click(installButton);

    const dialog = await screen.findByRole("dialog", { name: "Установка пакета" });
    expect(dialog).toBeInTheDocument();
  });
});
