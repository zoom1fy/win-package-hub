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
    expect(screen.getByText(/WINGUI_FAKE_PROVIDER/)).toBeInTheDocument();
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
});
