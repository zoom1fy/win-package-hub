import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import {
  fakeRef,
  makeDetails,
  makeInstalled,
  makeJob,
  makeProvider,
  makeSearchResult,
  makeSettings,
  makeSnapshot,
  makeSource,
  makeSubmitResult,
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
  // The source filter is only shown for >= 2 sources; existing tests default to none.
  vi.spyOn(api, "listSources").mockResolvedValue([]);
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

  it("retries a zero-hit Cyrillic query with a Latin fallback and explains the substitution", async () => {
    const steam = makeSummary({
      package: fakeRef("Valve.Steam"),
      name: "Steam",
      publisher: "Valve Corporation",
      latest_version: "2.10.91.91",
    });
    const searchSpy = vi.spyOn(api, "searchPackages").mockImplementation(({ query }) => {
      if (query.text === "стим") return Promise.resolve(makeSearchResult({ hits: [] }));
      if (query.text === "steam") return Promise.resolve(makeSearchResult({ hits: [steam] }));
      return Promise.resolve(makeSearchResult({ hits: [] }));
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<DiscoverPage />);
    fireEvent.change(screen.getByRole("textbox", { name: "Поиск по каталогу" }), {
      target: { value: "стим" },
    });

    expect(await screen.findByText("Steam", {}, { timeout: 2000 })).toBeInTheDocument();
    expect(screen.getByText("Показаны результаты для «steam»")).toBeInTheDocument();
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "стим", sources: null, limit: 50, exact_id: false },
    });
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "steam", sources: null, limit: 50, exact_id: false },
    });
  });

  it("prefers a broader layout fallback over a narrow accidental transliteration match", async () => {
    const searchSpy = vi.spyOn(api, "searchPackages").mockImplementation(({ query }) => {
      if (query.text === "пше") return Promise.resolve(makeSearchResult({ hits: [] }));
      if (query.text === "pshe") {
        return Promise.resolve(makeSearchResult({ hits: [firefox], truncated: false }));
      }
      if (query.text === "git") {
        return Promise.resolve(makeSearchResult({ hits: [git, firefox], truncated: true }));
      }
      return Promise.resolve(makeSearchResult({ hits: [] }));
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<DiscoverPage />);
    fireEvent.change(screen.getByRole("textbox", { name: "Поиск по каталогу" }), {
      target: { value: "пше" },
    });

    expect(await screen.findByText("Git", {}, { timeout: 2000 })).toBeInTheDocument();
    expect(screen.getByText("Показаны результаты для «git»")).toBeInTheDocument();
    expect(screen.getByText("Найдено: 2")).toBeInTheDocument();
    expect(screen.getByText("Показаны не все совпадения — уточните запрос")).toBeInTheDocument();
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "pshe", sources: null, limit: 50, exact_id: false },
    });
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "git", sources: null, limit: 50, exact_id: false },
    });
  });

  it("replaces a narrow Cyrillic match with a broader transliterated result", async () => {
    const searchSpy = vi.spyOn(api, "searchPackages").mockImplementation(({ query }) => {
      if (query.text === "гит") {
        return Promise.resolve(makeSearchResult({ hits: [firefox], truncated: false }));
      }
      if (query.text === "git") {
        return Promise.resolve(makeSearchResult({ hits: [git, firefox], truncated: true }));
      }
      return Promise.resolve(makeSearchResult({ hits: [firefox], truncated: false }));
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<DiscoverPage />);
    fireEvent.change(screen.getByRole("textbox", { name: "Поиск по каталогу" }), {
      target: { value: "гит" },
    });

    expect(await screen.findByText("Git", {}, { timeout: 2000 })).toBeInTheDocument();
    expect(screen.getByText("Показаны результаты для «git»")).toBeInTheDocument();
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "гит", sources: null, limit: 50, exact_id: false },
    });
    expect(searchSpy).toHaveBeenCalledWith({
      provider: "fake",
      query: { text: "git", sources: null, limit: 50, exact_id: false },
    });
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

  describe("real winget provider data", () => {
    function useWingetProvider() {
      useSessionStore.getState().hydrateFromSnapshot(
        makeSnapshot({
          seq: 1,
          providers: [
            makeProvider({
              id: "winget",
              status: {
                state: "ready",
                id: "winget",
                name: "Windows Package Manager",
                version: "1.30.320",
                cli_available: true,
              },
            }),
          ],
        }),
      );
    }

    it("shows an informative loading state for the winget provider and handles Enter without duplicates", async () => {
      useWingetProvider();
      let resolveSearch: (value: ReturnType<typeof makeSearchResult>) => void = () => undefined;
      const searchSpy = vi.spyOn(api, "searchPackages").mockReturnValue(
        new Promise((resolve) => {
          resolveSearch = resolve;
        }),
      );
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      const { container } = renderWithProviders(<DiscoverPage />);
      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
      fireEvent.change(input, { target: { value: "git" } });

      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });
      expect(searchSpy).toHaveBeenCalledWith({
        provider: "winget",
        query: { text: "git", sources: null, limit: 50, exact_id: false },
      });
      expect(
        screen.getAllByText("Поиск по источникам winget и Microsoft Store…").length,
      ).toBeGreaterThan(0);
      expect(
        screen.getByText("Первый запрос может занять несколько секунд: опрашиваются оба источника."),
      ).toBeInTheDocument();

      // Submitting the same query again while it is in flight must not issue a duplicate request.
      fireEvent.submit(input.closest("form") as HTMLFormElement);
      expect(searchSpy).toHaveBeenCalledTimes(1);

      const msstoreHit = makeSummary({
        package: fakeRef("9NBLGGH4NNS1", "msstore", "winget"),
        name: "Store Package",
        publisher: "Microsoft Corporation",
        latest_version: "1.0.0",
        icon_url: "https://cdn.winget.microsoft.com/icons/msstore/9nblggh4nns1.ico",
      });
      const wingetHit = makeSummary({
        package: fakeRef("Git.Git", "winget", "winget"),
        name: "Git",
        icon_url: "https://cdn.winget.microsoft.com/icons/git.git.ico",
      });
      resolveSearch(makeSearchResult({ hits: [wingetHit, msstoreHit], truncated: true }));

      expect(await screen.findByText("Store Package")).toBeInTheDocument();
      expect(screen.getByText("Найдено: 2")).toBeInTheDocument();
      expect(screen.getByText("Показаны не все совпадения — уточните запрос")).toBeInTheDocument();

      // Source badges distinguish winget and msstore hits; external icon_url is never rendered
      // as an <img> (CSP forbids https images), so there is no broken image.
      const storeRow = screen.getByText("Store Package").closest("button") as HTMLElement;
      expect(within(storeRow).getByText("msstore")).toHaveAttribute("title", "Источник: msstore");
      const gitRow = screen.getByText("Git").closest("button") as HTMLElement;
      expect(within(gitRow).getByText("winget")).toHaveAttribute("title", "Источник: winget");
      expect(container.querySelectorAll("img")).toHaveLength(0);

      // Enter on the unchanged query still does not create a duplicate request.
      fireEvent.submit(input.closest("form") as HTMLFormElement);
      expect(searchSpy).toHaveBeenCalledTimes(1);
    });

    it("lets stale responses arrive without overwriting newer query results", async () => {
      useWingetProvider();
      let resolveGit: (value: ReturnType<typeof makeSearchResult>) => void = () => undefined;
      let resolveSevenZip: (value: ReturnType<typeof makeSearchResult>) => void = () => undefined;
      const searchSpy = vi.spyOn(api, "searchPackages").mockImplementation(({ query }) => {
        if (query.text === "git") {
          return new Promise((resolve) => {
            resolveGit = resolve;
          });
        }
        return new Promise((resolve) => {
          resolveSevenZip = resolve;
        });
      });
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      renderWithProviders(<DiscoverPage />);
      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });

      fireEvent.change(input, { target: { value: "git" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });

      fireEvent.change(input, { target: { value: "7zip" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(2), { timeout: 2000 });

      const sevenZipHit = makeSummary({
        package: fakeRef("7zip.7zip", "winget", "winget"),
        name: "7-Zip",
        publisher: "Igor Pavlov",
        latest_version: "26.07",
      });
      resolveSevenZip(makeSearchResult({ hits: [sevenZipHit], truncated: false }));
      expect(await screen.findByText("7-Zip")).toBeInTheDocument();

      // The older "git" response resolves last but must not replace the "7zip" results.
      resolveGit(makeSearchResult({ hits: [git], truncated: false }));
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(screen.getByText("7-Zip")).toBeInTheDocument();
      expect(screen.queryByText("Git.Git")).not.toBeInTheDocument();
      expect(screen.getByText("Найдено: 1")).toBeInTheDocument();
    });

    it("renders 81 versions, license and homepage as text, and does not render the external icon", async () => {
      useWingetProvider();
      const wingetGit = makeSummary({
        package: fakeRef("Git.Git", "winget", "winget"),
        name: "Git",
        publisher: "The Git Development Community",
        latest_version: "2.56.1.2",
        icon_url: "https://cdn.winget.microsoft.com/icons/git.git.ico",
      });
      vi.spyOn(api, "searchPackages").mockResolvedValue(makeSearchResult({ hits: [wingetGit] }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
      const versions = Array.from({ length: 81 }, (_, index) => `2.${24 + index}.0`);
      const detailsSpy = vi.spyOn(api, "getPackageDetails").mockResolvedValue(
        makeDetails({
          package: fakeRef("Git.Git", "winget", "winget"),
          name: "Git",
          latest_version: "2.56.1.2",
          versions,
          icon_url: "https://cdn.winget.microsoft.com/icons/git.git.ico",
          description: "Git is a free and open source distributed version control system.",
        }),
      );

      const { container } = renderWithProviders(<DiscoverPage />);
      fireEvent.change(screen.getByRole("textbox", { name: "Поиск по каталогу" }), {
        target: { value: "git" },
      });
      const row = await screen.findByRole("button", { name: /Git\.Git/ }, { timeout: 2000 });
      fireEvent.click(row);

      await waitFor(() =>
        expect(detailsSpy).toHaveBeenCalledWith("winget", wingetGit.package),
      );
      expect(await screen.findByText("Версий в каталоге: 81")).toBeInTheDocument();
      const versionsBox = screen.getByLabelText("Версий в каталоге: 81");
      expect(versionsBox.querySelectorAll(".chip")).toHaveLength(81);
      // Newest version first, scrollable container.
      expect(versionsBox.firstElementChild).toHaveTextContent("2.104.0");

      expect(screen.getByText("GPL-2.0")).toBeInTheDocument();
      expect(screen.getByText("https://git-scm.com")).toBeInTheDocument();
      expect(screen.queryByRole("link", { name: /git-scm/ })).not.toBeInTheDocument();
      expect(container.querySelectorAll("img")).toHaveLength(0);
      expect(screen.getByText("Не установлен")).toBeInTheDocument();

      // The install dialog's version select handles all 81 versions (+ "latest").
      fireEvent.click(screen.getByRole("button", { name: "Установить" }));
      const dialog = await screen.findByRole("dialog", { name: "Установка пакета" });
      const select = within(dialog).getByLabelText("Версия") as HTMLSelectElement;
      expect(select.querySelectorAll("option")).toHaveLength(82);
      expect(select.options[0]).toHaveTextContent("Последняя доступная (2.56.1.2)");
      // Newest first: 2.104.0 is the last generated version and follows "latest".
      expect(select.options[1].value).toBe("2.104.0");
    });

    it("retries a timed-out search from 'Найти' without creating duplicate requests", async () => {
      useWingetProvider();
      const searchSpy = vi
        .spyOn(api, "searchPackages")
        .mockRejectedValueOnce({
          code: "timeout",
          message: "operation `search` timed out",
          retryable: true,
        })
        .mockResolvedValueOnce(makeSearchResult({ hits: [git] }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      renderWithProviders(<DiscoverPage />);
      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
      fireEvent.change(input, { target: { value: "git" } });

      await screen.findByText("Не удалось выполнить поиск", undefined, { timeout: 2000 });
      expect(screen.getByText("Превышено время ожидания")).toBeInTheDocument();
      expect(screen.getByText("operation `search` timed out")).toBeInTheDocument();
      expect(searchSpy).toHaveBeenCalledTimes(1);

      // "Найти" with the unchanged failed query retries once.
      fireEvent.click(screen.getByRole("button", { name: "Найти" }));
      expect(await screen.findByText("Git")).toBeInTheDocument();
      expect(searchSpy).toHaveBeenCalledTimes(2);

      // Clicking again after success does not refetch an unchanged, fresh query.
      fireEvent.click(screen.getByRole("button", { name: "Найти" }));
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(searchSpy).toHaveBeenCalledTimes(2);
    });

    it("submits a single upgrade from details with the same install defaults as upgrade_all", async () => {
      const pkg = fakeRef("GitHub.cli", "winget", "winget");
      useSessionStore.getState().hydrateFromSnapshot(
        makeSnapshot({
          seq: 1,
          providers: [
            makeProvider({
              id: "winget",
              status: {
                state: "ready",
                id: "winget",
                name: "Windows Package Manager",
                version: "1.30.320",
                cli_available: true,
              },
            }),
          ],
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
      const hit = makeSummary({ package: pkg, name: "GitHub CLI", latest_version: "2.108.0" });
      const installed = makeInstalled({
        package: pkg,
        name: "GitHub CLI",
        installed_version: "2.102.0",
        scope: "user",
      });
      const upgrade = makeUpgrade({
        package: pkg,
        name: "GitHub CLI",
        installed_version: "2.102.0",
        available_version: "2.108.0",
        scope: "user",
      });
      vi.spyOn(api, "searchPackages").mockResolvedValue(makeSearchResult({ hits: [hit] }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([installed]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([upgrade]);
      vi.spyOn(api, "getPackageDetails").mockResolvedValue(
        makeDetails({ package: pkg, name: "GitHub CLI" }),
      );
      const submitSpy = vi.spyOn(api, "submitJob").mockResolvedValue(
        makeSubmitResult({
          job: makeJob({ id: "job-up", action: "upgrade", title: "Upgrade GitHub.cli" }),
        }),
      );

      renderWithProviders(<DiscoverPage />);
      fireEvent.change(screen.getByRole("textbox", { name: "Поиск по каталогу" }), {
        target: { value: "github" },
      });
      const row = await screen.findByRole("button", { name: /GitHub CLI/ }, { timeout: 2000 });
      fireEvent.click(row);

      const upgradeButton = await screen.findByRole("button", { name: "Обновить" });
      await waitFor(() => expect(upgradeButton).toBeEnabled());
      fireEvent.click(upgradeButton);

      await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
      expect(submitSpy).toHaveBeenCalledWith({
        action: "upgrade",
        package: pkg,
        version: "2.108.0",
        scope: "user",
        mode: "silent",
        accept_package_agreements: true,
        skip_dependencies: true,
      });
    });
  });

  describe("source filter", () => {
    const WINGET_SOURCES = [
      makeSource({ id: "winget", name: "winget", type: "Microsoft.PreIndexed.Package" }),
      makeSource({ id: "msstore", name: "msstore", type: "Microsoft.Store" }),
    ];

    function hydrateWingetProvider() {
      useSessionStore.getState().hydrateFromSnapshot(
        makeSnapshot({
          seq: 1,
          providers: [
            makeProvider({
              id: "winget",
              status: {
                state: "ready",
                id: "winget",
                name: "Windows Package Manager",
                version: "1.30.320",
                cli_available: true,
              },
            }),
          ],
        }),
      );
    }

    it("shows the source filter for two sources and re-runs the search for the chosen source", async () => {
      hydrateWingetProvider();
      vi.mocked(api.listSources).mockResolvedValue(WINGET_SOURCES);
      const searchSpy = vi
        .spyOn(api, "searchPackages")
        .mockResolvedValue(makeSearchResult({ hits: [git], truncated: false }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      renderWithProviders(<DiscoverPage />);

      // The filter appears once the provider reports >= 2 sources.
      const select = (await screen.findByLabelText("Источник")) as HTMLSelectElement;
      expect(Array.from(select.options).map((option) => [option.value, option.textContent])).toEqual([
        ["", "Все источники"],
        ["winget", "winget"],
        ["msstore", "msstore"],
      ]);
      expect(select.value).toBe("");
      expect(api.listSources).toHaveBeenCalledWith("winget");

      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
      fireEvent.change(input, { target: { value: "git" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });
      expect(searchSpy).toHaveBeenLastCalledWith({
        provider: "winget",
        query: { text: "git", sources: null, limit: 50, exact_id: false },
      });
      expect(await screen.findByText("Git")).toBeInTheDocument();

      // Choosing `winget` restarts the search restricted to that source (no msstore).
      fireEvent.change(select, { target: { value: "winget" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(2), { timeout: 2000 });
      expect(searchSpy).toHaveBeenLastCalledWith({
        provider: "winget",
        query: { text: "git", sources: ["winget"], limit: 50, exact_id: false },
      });

      // "Все источники" goes back to sources: null.
      fireEvent.change(select, { target: { value: "" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(3), { timeout: 2000 });
      expect(searchSpy).toHaveBeenLastCalledWith({
        provider: "winget",
        query: { text: "git", sources: null, limit: 50, exact_id: false },
      });

      // Selecting another source triggers its own search.
      fireEvent.change(select, { target: { value: "msstore" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(4), { timeout: 2000 });
      expect(searchSpy).toHaveBeenLastCalledWith({
        provider: "winget",
        query: { text: "git", sources: ["msstore"], limit: 50, exact_id: false },
      });
      expect(select.value).toBe("msstore");
    });

    it("does not show the filter or break search when loading sources fails", async () => {
      hydrateWingetProvider();
      vi.mocked(api.listSources).mockRejectedValue({
        code: "unavailable",
        message: "source listing failed",
        retryable: false,
      });
      const searchSpy = vi
        .spyOn(api, "searchPackages")
        .mockResolvedValue(makeSearchResult({ hits: [git], truncated: false }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      renderWithProviders(<DiscoverPage />);
      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
      fireEvent.change(input, { target: { value: "git" } });

      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });
      expect(searchSpy).toHaveBeenCalledWith({
        provider: "winget",
        query: { text: "git", sources: null, limit: 50, exact_id: false },
      });
      expect(await screen.findByText("Git")).toBeInTheDocument();
      expect(screen.queryByLabelText("Источник")).not.toBeInTheDocument();
      // No error banner from the failed source listing intrudes on the search results.
      expect(screen.queryByText("Не удалось загрузить источники")).not.toBeInTheDocument();
    });

    it("hides the filter when the provider reports a single source", async () => {
      hydrateWingetProvider();
      vi.mocked(api.listSources).mockResolvedValue([
        makeSource({ id: "winget", name: "winget", type: "Microsoft.PreIndexed.Package" }),
      ]);
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
      renderWithProviders(<DiscoverPage />);

      await waitFor(() => expect(api.listSources).toHaveBeenCalledWith("winget"));
      expect(screen.queryByLabelText("Источник")).not.toBeInTheDocument();
    });

    it("resets the source selection when the provider changes", async () => {
      hydrateWingetProvider();
      vi.mocked(api.listSources).mockImplementation(async (provider) =>
        provider === "winget"
          ? WINGET_SOURCES
          : [makeSource({ id: "fake", name: "fake", type: "fake" })],
      );
      const searchSpy = vi
        .spyOn(api, "searchPackages")
        .mockResolvedValue(makeSearchResult({ hits: [git], truncated: false }));
      vi.spyOn(api, "listInstalled").mockResolvedValue([]);
      vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

      renderWithProviders(<DiscoverPage />);
      const select = await screen.findByLabelText("Источник");
      fireEvent.change(select, { target: { value: "winget" } });
      const input = screen.getByRole("textbox", { name: "Поиск по каталогу" });
      fireEvent.change(input, { target: { value: "git" } });
      await waitFor(() => expect(searchSpy).toHaveBeenCalledTimes(1), { timeout: 2000 });
      expect(searchSpy).toHaveBeenLastCalledWith({
        provider: "winget",
        query: { text: "git", sources: ["winget"], limit: 50, exact_id: false },
      });

      // Switching to a provider with a single source hides the filter and drops the old
      // source selection: the search runs against all sources of the new provider.
      act(() => {
        useSessionStore.getState().hydrateFromSnapshot(
          makeSnapshot({ seq: 2, providers: [makeProvider()] }),
        );
      });
      await waitFor(() => expect(screen.queryByLabelText("Источник")).not.toBeInTheDocument());
      await waitFor(() =>
        expect(searchSpy).toHaveBeenLastCalledWith({
          provider: "fake",
          query: { text: "git", sources: null, limit: 50, exact_id: false },
        }),
      );
    });
  });
});
