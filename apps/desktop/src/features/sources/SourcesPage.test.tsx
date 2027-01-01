import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { HelperStateDto, ProviderSnapshotDto } from "../../bindings";
import { describeHelperCode } from "../../lib/errors";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { makeProvider, makeSnapshot, makeSource } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { HelperCard } from "./HelperCard";
import { SourcesPage } from "./SourcesPage";

const WINGET_READY: ProviderSnapshotDto = makeProvider({
  id: "winget",
  status: {
    state: "ready",
    id: "winget",
    name: "Windows Package Manager",
    version: "1.30.320",
    cli_available: true,
  },
});

function hydrateHelper(helperState: HelperStateDto) {
  useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ helper_state: helperState }));
}

describe("Sources helper card", () => {
  it("renders the inactive state with disabled helper actions", () => {
    hydrateHelper({ state: "inactive" });
    vi.spyOn(api, "listSources").mockResolvedValue([]);
    renderWithProviders(<SourcesPage />);

    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Помощник не запущен", { selector: ".badge" })).toBeInTheDocument();
    expect(within(card).getByText(/Он запустится автоматически/)).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeDisabled();
    // The provider card and its status check button remain on the page.
    expect(screen.getByRole("article", { name: "Fake Provider" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Проверить состояние" })).toBeInTheDocument();
  });

  it("renders the starting state with a spinner and disabled actions", () => {
    hydrateHelper({ state: "starting" });
    renderWithProviders(<HelperCard />, { withRouter: false });

    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Запуск помощника…")).toBeInTheDocument();
    expect(within(card).getByText(/Подтвердите запрос контроля учётных записей/)).toBeInTheDocument();
    expect(card.querySelector(".provider-card-lg__identity .status-dot--pulse")).not.toBeNull();
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeDisabled();
  });

  it("renders the active state with a human hint and working stop/restart actions (no versions or pid)", async () => {
    const user = userEvent.setup();
    hydrateHelper({
      state: "active",
      version: "0.1.0",
      winget_version: "1.30.320",
      pid: 4242,
    });
    const stopSpy = vi.spyOn(api, "helperStop").mockResolvedValue({ state: "inactive" });

    renderWithProviders(<HelperCard />, { withRouter: false });
    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Помощник готов")).toBeInTheDocument();
    expect(
      within(card).getByText("Помощник запущен и готов выполнять операции с правами администратора."),
    ).toBeInTheDocument();
    // Raw helper/winget versions and PID stay out of the user-facing UI.
    expect(card.textContent).not.toContain("0.1.0");
    expect(card.textContent).not.toContain("1.30.320");
    expect(card.textContent).not.toContain("4242");
    expect(card.textContent).not.toContain("win-package-hub-helper");

    const stopButton = within(card).getByRole("button", { name: "Остановить" });
    const restartButton = within(card).getByRole("button", { name: "Перезапустить" });
    expect(stopButton).toBeEnabled();
    expect(restartButton).toBeEnabled();

    await user.click(stopButton);
    await waitFor(() => expect(stopSpy).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(useSessionStore.getState().helperState).toEqual({ state: "inactive" }),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Помощник остановлен",
    });
    // State from the response (inactive) disables the actions.
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeDisabled();
    expect(within(card).getByText("Помощник не запущен")).toBeInTheDocument();
  });

  it("restarts the helper and shows a toast", async () => {
    const user = userEvent.setup();
    hydrateHelper({ state: "active", version: "0.1.0" });
    const restartSpy = vi.spyOn(api, "helperRestart").mockResolvedValue({ state: "inactive" });

    renderWithProviders(<HelperCard />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Перезапустить" }));

    await waitFor(() => expect(restartSpy).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(useSessionStore.getState().helperState).toEqual({ state: "inactive" }),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Помощник перезапущен",
    });
  });

  it("renders the unavailable state with a human explanation and no raw code or message", () => {
    hydrateHelper({
      state: "unavailable",
      code: "helper_not_found",
      message: "win-package-hub-helper.exe was not found next to win-package-hub.exe",
    });
    renderWithProviders(<HelperCard />, { withRouter: false });

    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Помощник недоступен")).toBeInTheDocument();
    expect(within(card).getByText("Помощник повышения прав не найден")).toBeInTheDocument();
    expect(
      within(card).getByText(/win-package-hub-helper\.exe не найден рядом с приложением/),
    ).toBeInTheDocument();
    expect(card.textContent).not.toContain("helper_not_found");
    expect(card.textContent).not.toContain("was not found next to");
    // Unavailable is actionable: the helper may still be alive (e.g. uac_declined / lost).
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeEnabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeEnabled();
  });

  it("renders every helper unavailable code with a Russian explanation and no raw code", () => {
    for (const code of [
      "helper_uac_declined",
      "helper_not_found",
      "helper_launch_failed",
      "helper_connect_timeout",
      "helper_handshake_failed",
      "helper_version_mismatch",
      "helper_protocol_error",
      "helper_timeout",
      "helper_lost",
      "helper_busy",
      "helper_invalid_request",
    ]) {
      hydrateHelper({ state: "unavailable", code, message: `diagnostic for ${code}` });
      const view = renderWithProviders(<HelperCard />, { withRouter: false });
      const card = screen.getByRole("article", { name: "Помощник повышения прав" });
      const info = describeHelperCode(code);
      expect(within(card).getByText(info.title)).toBeInTheDocument();
      expect(card.textContent).toContain(info.hint);
      expect(card.textContent).not.toContain(code);
      expect(card.textContent).not.toContain(`diagnostic for ${code}`);
      expect(card.textContent).not.toContain("Помощник недоступен —");
      view.unmount();
    }
  });

  it("shows a dedicated conflict toast when stopping/restarting during an elevated job", async () => {
    const user = userEvent.setup();
    hydrateHelper({ state: "active", version: "0.1.0" });
    vi.spyOn(api, "helperStop").mockRejectedValue({
      code: "conflict",
      message: "elevated job is active",
      retryable: false,
    });
    vi.spyOn(api, "helperRestart").mockRejectedValue({
      code: "conflict",
      message: "elevated job is active",
      retryable: false,
    });

    renderWithProviders(<HelperCard />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Остановить" }));

    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "error",
        title: "Нельзя остановить помощника, пока выполняется операция с правами администратора",
      }),
    );
    // The helper state is unchanged after a conflict.
    expect(useSessionStore.getState().helperState).toEqual({ state: "active", version: "0.1.0" });

    await user.click(screen.getByRole("button", { name: "Перезапустить" }));
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "error",
        title: "Нельзя перезапустить помощника, пока выполняется операция с правами администратора",
      }),
    );
  });

  it("maps other helper action failures through describeError without raw codes", async () => {
    const user = userEvent.setup();
    hydrateHelper({ state: "unavailable", code: "helper_lost", message: "pipe closed" });
    vi.spyOn(api, "helperStop").mockRejectedValue({
      code: "ipc_failure",
      message: "IPC channel closed",
      retryable: false,
    });

    renderWithProviders(<HelperCard />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Остановить" }));

    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "error",
        title: "Не удалось выполнить действие с помощником",
      }),
    );
    const toast = useUiStore.getState().toasts.at(-1);
    expect(toast?.description).toContain("Не удалось вызвать команду приложения");
    expect(toast?.description).toMatch(/Проверьте, что приложение запущено/);
    expect(toast?.description).not.toContain("ipc_failure");
  });
});

describe("SourcesPage source list", () => {
  function hydrateProvider(provider: ProviderSnapshotDto = WINGET_READY) {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({ seq: 1, providers: [provider] }),
    );
  }

  it("renders the configured sources in human form with descriptions and an explicit badge", async () => {
    const spy = vi.spyOn(api, "listSources").mockResolvedValue([
      makeSource({
        id: "winget",
        name: "winget",
        type: "Microsoft.PreIndexed.Package",
        argument: "https://cdn.winget.microsoft.com/cache",
        explicit: false,
      }),
      makeSource({
        id: "msstore",
        name: "msstore",
        type: "Microsoft.Store",
        argument: null,
        explicit: false,
      }),
      makeSource({
        id: "winget-font",
        name: "winget-font",
        type: "Microsoft.PreIndexed.Package",
        argument: "https://cdn.winget.microsoft.com/fonts",
        explicit: true,
      }),
      makeSource({
        id: "corp",
        name: "corp",
        type: "Microsoft.PreIndexed.Package",
        argument: null,
        explicit: false,
      }),
    ]);
    hydrateProvider();
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    const rows = await within(panel).findAllByRole("listitem");
    expect(spy).toHaveBeenCalledWith("winget");
    expect(rows).toHaveLength(4);

    expect(rows[0]).toHaveTextContent("winget");
    expect(rows[0]).toHaveTextContent("Основной каталог winget");
    expect(within(rows[0]).queryByText("Пользовательский")).not.toBeInTheDocument();

    expect(rows[1]).toHaveTextContent("msstore");
    expect(rows[1]).toHaveTextContent("Магазин Microsoft Store");

    expect(rows[2]).toHaveTextContent("winget-font");
    expect(rows[2]).toHaveTextContent("Каталог шрифтов winget");
    expect(within(rows[2]).getByText("Пользовательский")).toBeInTheDocument();

    expect(rows[3]).toHaveTextContent("corp");
    expect(rows[3]).toHaveTextContent("Источник пакетов");

    // Raw source fields (id/type/argument), capabilities grid and the roadmap banner are gone.
    for (const row of rows) {
      expect(row.textContent).not.toContain("Microsoft.PreIndexed.Package");
      expect(row.textContent).not.toContain("Microsoft.Store");
      expect(row.textContent).not.toContain("https://cdn.winget.microsoft.com");
      expect(row.textContent).not.toContain("Аргумент");
    }
    expect(screen.queryByText("Возможности провайдера")).not.toBeInTheDocument();
    expect(screen.queryByText("CLI доступен")).not.toBeInTheDocument();
    expect(
      screen.queryByText(/появятся в следующих версиях/),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Добавить источник/ })).not.toBeInTheDocument();

    // Provider card (name, badge, version, check button) and helper card remain.
    const providerCard = screen.getByRole("article", { name: "Windows Package Manager" });
    expect(within(providerCard).getByText("Готов")).toBeInTheDocument();
    expect(within(providerCard).getByText("версия 1.30.320")).toBeInTheDocument();
    expect(within(providerCard).getByRole("button", { name: "Проверить состояние" })).toBeInTheDocument();
    expect(within(providerCard).queryByText("winget")).not.toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Помощник повышения прав" })).toBeInTheDocument();
  });

  it("shows a skeleton while sources are loading", () => {
    vi.spyOn(api, "listSources").mockReturnValue(new Promise(() => undefined));
    hydrateProvider();
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    const status = within(panel).getByRole("status");
    expect(status).toHaveAttribute("aria-busy", "true");
    expect(panel.querySelectorAll(".skeleton").length).toBeGreaterThan(0);
  });

  it("shows an error state with retry when loading sources fails", async () => {
    const user = userEvent.setup();
    const spy = vi
      .spyOn(api, "listSources")
      .mockRejectedValueOnce({
        code: "unavailable",
        message: "COM catalog is unavailable",
        retryable: false,
      })
      .mockResolvedValueOnce([
        makeSource({ id: "winget", name: "winget", type: "Microsoft.PreIndexed.Package" }),
      ]);
    hydrateProvider();
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    expect(await within(panel).findByText("Не удалось загрузить источники")).toBeInTheDocument();
    expect(within(panel).getByText("Провайдер недоступен")).toBeInTheDocument();
    expect(
      within(panel).getByText(/Проверьте статус провайдера на странице «Источники»/),
    ).toBeInTheDocument();
    // Raw code and diagnostic live only in the collapsed technical details.
    const tech = panel.querySelector("details.tech-details") as HTMLElement | null;
    expect(tech).not.toBeNull();
    expect(tech).not.toHaveAttribute("open");
    expect(within(tech as HTMLElement).getByText("unavailable")).toBeInTheDocument();
    expect(within(tech as HTMLElement).getByText("COM catalog is unavailable")).toBeInTheDocument();
    expect(panel.querySelector(".code-chip")).toBeNull();

    await user.click(within(panel).getByRole("button", { name: "Повторить" }));
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(2));
    expect(await within(panel).findAllByRole("listitem")).toHaveLength(1);
    expect(within(panel).getByText("Основной каталог winget")).toBeInTheDocument();
    expect(within(panel).queryByText("Microsoft.PreIndexed.Package")).not.toBeInTheDocument();
  });

  it("shows an empty state when the provider reports no sources", async () => {
    vi.spyOn(api, "listSources").mockResolvedValue([]);
    hydrateProvider();
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    expect(await within(panel).findByText("Источники не настроены")).toBeInTheDocument();
    expect(
      within(panel).getByText("Провайдер не сообщил ни об одном источнике пакетов."),
    ).toBeInTheDocument();
  });

  it("does not query sources while the provider is unusable and explains why", () => {
    const spy = vi.spyOn(api, "listSources").mockResolvedValue([]);
    hydrateProvider(
      makeProvider({
        id: "winget",
        status: { state: "unavailable", reason: "app_installer_missing", details: null },
      }),
    );
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    expect(
      within(panel).getByText("Список источников недоступен, пока провайдер не готов."),
    ).toBeInTheDocument();
    expect(spy).not.toHaveBeenCalled();
  });

  it("explains an unavailable provider with a human reason and hint, without raw codes", () => {
    vi.spyOn(api, "listSources").mockResolvedValue([]);
    hydrateProvider(
      makeProvider({
        id: "winget",
        status: {
          state: "unavailable",
          reason: "app_installer_missing",
          details: "COM server is not registered",
        },
      }),
    );
    renderWithProviders(<SourcesPage />);

    const card = screen.getByRole("article", { name: "winget" });
    expect(within(card).getByText("Недоступен")).toBeInTheDocument();
    expect(
      within(card).getByText("App Installer (winget) не установлен или не зарегистрирован."),
    ).toBeInTheDocument();
    expect(
      within(card).getByText(
        "Установите или обновите App Installer из Microsoft Store и нажмите «Проверить снова».",
      ),
    ).toBeInTheDocument();
    expect(card.textContent).not.toContain("app_installer_missing");
    expect(card.textContent).not.toContain("COM server is not registered");
    expect(within(card).getByRole("button", { name: "Проверить состояние" })).toBeInTheDocument();
  });
});
