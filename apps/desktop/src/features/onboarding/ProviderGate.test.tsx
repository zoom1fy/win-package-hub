import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { makeProvider, makeSnapshot } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { ProviderGate } from "./ProviderGate";

beforeEach(() => {
  vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
  vi.spyOn(api, "listInstalled").mockResolvedValue([]);
});

describe("ProviderGate onboarding", () => {
  it("explains an unavailable provider and retries the health check", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider({
            status: {
              state: "unavailable",
              reason: "app_installer_missing",
              details: "COM server for Microsoft.Management.Deployment is not registered",
            },
          }),
        ],
      }),
    );
    const refreshSpy = vi.spyOn(api, "refreshProviderStatus").mockResolvedValue({
      state: "ready",
      id: "fake",
      name: "Fake Provider",
      version: "1.0.0",
      cli_available: true,
    });

    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByRole("heading", { name: "Провайдер недоступен" })).toBeInTheDocument();
    expect(screen.getByText("app_installer_missing")).toBeInTheDocument();
    expect(
      screen.getByText("App Installer (winget) не установлен или не зарегистрирован."),
    ).toBeInTheDocument();
    expect(
      screen.getByText("COM server for Microsoft.Management.Deployment is not registered"),
    ).toBeInTheDocument();
    expect(screen.queryByText("Каталог доступен")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Повторить проверку" }));

    await waitFor(() => expect(refreshSpy).toHaveBeenCalledWith("fake"));
    expect(await screen.findByText("Каталог доступен")).toBeInTheDocument();
    expect(useSessionStore.getState().providers[0]?.status.state).toBe("ready");
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Статус провайдера обновлён",
    });
  });

  it("shows a warning banner above the content for a degraded provider", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        providers: [makeProvider({ status: { state: "degraded", reason: "no_usable_sources" } })],
      }),
    );
    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByText("Провайдер работает с ограничениями")).toBeInTheDocument();
    expect(screen.getByText("no_usable_sources")).toBeInTheDocument();
    expect(screen.getByText("Каталог доступен")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Повторить проверку" })).toBeInTheDocument();
  });

  it("shows a waiting screen while the provider is being checked", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({ providers: [makeProvider({ status: { state: "checking" } })] }),
    );
    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByRole("heading", { name: "Проверка провайдера…" })).toBeInTheDocument();
    expect(screen.queryByText("Каталог доступен")).not.toBeInTheDocument();
  });

  it("explains how to start when no providers are registered", () => {
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ providers: [] }));
    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByRole("heading", { name: "Провайдер не зарегистрирован" })).toBeInTheDocument();
    expect(screen.getByText(/WPH_FAKE_PROVIDER/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить проверку" })).not.toBeInTheDocument();
  });

  it("reports a failed health check through an error toast and stays unavailable", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider({ status: { state: "unavailable", reason: "worker_unavailable" } }),
        ],
      }),
    );
    vi.spyOn(api, "refreshProviderStatus").mockRejectedValue({
      code: "timeout",
      message: "status check timed out",
      retryable: true,
    });

    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    await user.click(screen.getByRole("button", { name: "Повторить проверку" }));

    await waitFor(() => expect(useUiStore.getState().toasts).toHaveLength(1));
    expect(useUiStore.getState().toasts[0]).toMatchObject({
      kind: "error",
      title: "Не удалось проверить статус провайдера",
    });
    expect(screen.queryByText("Каталог доступен")).not.toBeInTheDocument();
  });

  it("explains winmd_missing with an installation hint and monospace details", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider({
            status: {
              state: "unavailable",
              reason: "winmd_missing",
              details: "0x80073D54: Microsoft.Management.Deployment.winmd was not found next to win-package-hub.exe",
            },
          }),
        ],
      }),
    );
    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByRole("heading", { name: "Провайдер недоступен" })).toBeInTheDocument();
    expect(screen.getByText("winmd_missing")).toBeInTheDocument();
    expect(screen.getByText("Не найден компонент Windows.Management.Deployment (winmd).")).toBeInTheDocument();
    expect(screen.getByText(/Файл Microsoft\.Management\.Deployment\.winmd должен лежать рядом с win-package-hub\.exe/)).toBeInTheDocument();
    const details = screen.getByText(/0x80073D54/);
    expect(details).toHaveClass("provider-facts__details");
    expect(screen.getByRole("button", { name: "Повторить проверку" })).toBeInTheDocument();
    expect(screen.queryByText("Каталог доступен")).not.toBeInTheDocument();
  });

  it("explains no_usable_sources in degraded mode and shows details collapsed", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        providers: [
          makeProvider({
            status: {
              state: "degraded",
              reason: "no_usable_sources",
              details: "0 usable sources out of 2 (winget, msstore)",
            },
          }),
        ],
      }),
    );
    const { container } = renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByText("Провайдер работает с ограничениями")).toBeInTheDocument();
    expect(screen.getByText("no_usable_sources")).toBeInTheDocument();
    expect(screen.getByText("Нет доступных источников пакетов.")).toBeInTheDocument();
    expect(screen.getByText(/Проверьте список источников/)).toBeInTheDocument();
    // Content stays available in degraded mode; diagnostics are collapsed in <details>.
    expect(screen.getByText("Каталог доступен")).toBeInTheDocument();
    const details = container.querySelector("details.provider-banner__details");
    expect(details).not.toBeNull();
    expect(details?.querySelector("summary")).toHaveTextContent("Диагностика");
    expect(details?.querySelector(".provider-banner__details-text")).toHaveTextContent(
      "0 usable sources out of 2 (winget, msstore)",
    );
    expect(screen.getByRole("button", { name: "Повторить проверку" })).toBeInTheDocument();
  });

  it("waits without showing an error while the provider status is checking", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({ providers: [makeProvider({ status: { state: "checking" } })] }),
    );
    renderWithProviders(
      <ProviderGate>
        <div>Каталог доступен</div>
      </ProviderGate>,
      { withRouter: false },
    );

    expect(screen.getByRole("heading", { name: "Проверка провайдера…" })).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Провайдер недоступен" })).not.toBeInTheDocument();
    expect(screen.queryByText("Каталог доступен")).not.toBeInTheDocument();
  });
});
