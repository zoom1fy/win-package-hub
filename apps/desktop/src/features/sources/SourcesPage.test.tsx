import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { HelperStateDto, ProviderSnapshotDto } from "../../bindings";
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
    expect(within(card).getByText("Не запущен")).toBeInTheDocument();
    expect(within(card).getByText(/Помощник не запущен/)).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeDisabled();
    // The provider card and its status check button remain on the page.
    expect(screen.getByRole("article", { name: "Fake Provider" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Проверить статус" })).toBeInTheDocument();
  });

  it("renders the starting state with a spinner and disabled actions", () => {
    hydrateHelper({ state: "starting" });
    renderWithProviders(<HelperCard />, { withRouter: false });

    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Запуск…")).toBeInTheDocument();
    expect(within(card).getByText(/Подтвердите запрос контроля учётных записей/)).toBeInTheDocument();
    expect(card.querySelector(".provider-card-lg__identity .status-dot--pulse")).not.toBeNull();
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeDisabled();
  });

  it("renders the active state with versions, pid and working stop/restart actions", async () => {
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
    expect(within(card).getByText("Активен")).toBeInTheDocument();
    expect(within(card).getByText("0.1.0")).toBeInTheDocument();
    expect(within(card).getByText("1.30.320")).toBeInTheDocument();
    expect(within(card).getByText("4242")).toBeInTheDocument();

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
    expect(within(card).getByText("Не запущен")).toBeInTheDocument();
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

  it("renders unavailable code, message and a localized hint", () => {
    hydrateHelper({
      state: "unavailable",
      code: "helper_not_found",
      message: "win-package-hub-helper.exe was not found next to win-package-hub.exe",
    });
    renderWithProviders(<HelperCard />, { withRouter: false });

    const card = screen.getByRole("article", { name: "Помощник повышения прав" });
    expect(within(card).getByText("Недоступен")).toBeInTheDocument();
    expect(within(card).getByText("helper_not_found")).toBeInTheDocument();
    expect(
      within(card).getByText("win-package-hub-helper.exe was not found next to win-package-hub.exe"),
    ).toBeInTheDocument();
    expect(within(card).getByText(/win-package-hub-helper\.exe не найден рядом с приложением/)).toBeInTheDocument();
    // Unavailable is actionable: the helper may still be alive (e.g. uac_declined / lost).
    expect(within(card).getByRole("button", { name: "Остановить" })).toBeEnabled();
    expect(within(card).getByRole("button", { name: "Перезапустить" })).toBeEnabled();
  });

  it("renders every helper unavailable code with a Russian explanation", () => {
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
      expect(within(card).getByText(code)).toBeInTheDocument();
      expect(within(card).getByText(`diagnostic for ${code}`)).toBeInTheDocument();
      expect(card.textContent).toMatch(/[А-Яа-яЁё]/);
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

  it("maps other helper action failures through describeError", async () => {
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
    expect(toast?.description).toContain("ipc_failure");
    expect(toast?.description).toMatch(/Не удалось вызвать команду приложения/);
  });
});

describe("SourcesPage source list", () => {
  function hydrateProvider(provider: ProviderSnapshotDto = WINGET_READY) {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({ seq: 1, providers: [provider] }),
    );
  }

  it("renders the configured sources with name, id, type, argument and explicit badge", async () => {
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
    ]);
    hydrateProvider();
    renderWithProviders(<SourcesPage />);

    const panel = screen.getByRole("region", { name: "Источники провайдера" });
    const rows = await within(panel).findAllByRole("listitem");
    expect(spy).toHaveBeenCalledWith("winget");
    expect(rows).toHaveLength(3);

    expect(rows[0]).toHaveTextContent("winget");
    expect(rows[0]).toHaveTextContent("Microsoft.PreIndexed.Package");
    expect(rows[0]).toHaveTextContent("https://cdn.winget.microsoft.com/cache");
    expect(within(rows[0]).queryByText("Пользовательский")).not.toBeInTheDocument();

    expect(rows[1]).toHaveTextContent("msstore");
    expect(rows[1]).toHaveTextContent("Microsoft.Store");
    expect(rows[1]).not.toHaveTextContent("Аргумент");

    expect(rows[2]).toHaveTextContent("winget-font");
    expect(within(rows[2]).getByText("Пользовательский")).toBeInTheDocument();
    expect(rows[2]).toHaveTextContent("https://cdn.winget.microsoft.com/fonts");

    // Provider card, capabilities and helper card remain on the page; the old placeholder
    // banner is replaced by a short note about future source management.
    expect(screen.getByRole("article", { name: "Windows Package Manager" })).toBeInTheDocument();
    expect(screen.getByText("Возможности провайдера")).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Помощник повышения прав" })).toBeInTheDocument();
    expect(
      screen.getByText(
        "Добавление, удаление и обновление источников, а также принятие соглашений появятся в следующих версиях.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Добавить источник/ })).not.toBeInTheDocument();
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
    expect(within(panel).getByText("COM catalog is unavailable")).toBeInTheDocument();
    expect(within(panel).getByText("unavailable")).toBeInTheDocument();

    await user.click(within(panel).getByRole("button", { name: "Повторить" }));
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(2));
    expect(await within(panel).findAllByRole("listitem")).toHaveLength(1);
    expect(within(panel).getByText("Microsoft.PreIndexed.Package")).toBeInTheDocument();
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
});
