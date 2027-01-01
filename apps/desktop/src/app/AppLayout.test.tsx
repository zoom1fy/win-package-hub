import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { createQueryClient, queryKeys } from "../lib/queryClient";
import { api } from "../lib/ipc";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import {
  fakeRef,
  makeJob,
  makeProvider,
  makeSnapshot,
  makeUpgrade,
} from "../test/fixtures";
import { AppLayout } from "./AppLayout";

function renderLayout(queryClient: ReturnType<typeof createQueryClient> = createQueryClient()) {
  const result = render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/discover"]}>
        <Routes>
          <Route element={<AppLayout />}>
            <Route path="/discover" element={<div>Discover content</div>} />
          </Route>
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...result, queryClient };
}

describe("AppLayout sidebar", () => {
  it("shows active job and upgrade badges, the provider indicator and the job dock", () => {
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1 }));
    useJobsStore.getState().hydrate(
      makeSnapshot({
        seq: 1,
        active_jobs: [
          makeJob({ id: "job-run", state: "running", revision: 2, progress: { fraction: 0.25, updated_at: "2026-12-31T10:00:00Z" } }),
          makeJob({ id: "job-queue", state: "queued", action: "uninstall", target: fakeRef("7zip.7zip") }),
          makeJob({ id: "job-done", state: "succeeded", revision: 3 }),
        ],
      }),
    );
    const upgrades = [
      makeUpgrade(),
      makeUpgrade({ package: fakeRef("Mozilla.Firefox"), name: "Mozilla Firefox" }),
    ];
    vi.spyOn(api, "listUpgrades").mockResolvedValue(upgrades);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    const queryClient = createQueryClient();
    queryClient.setQueryData(queryKeys.upgrades("fake"), upgrades);
    queryClient.setQueryData(queryKeys.installed("fake"), []);
    renderLayout(queryClient);

    expect(screen.getByText("Discover content")).toBeInTheDocument();

    // Sidebar: Activity badge counts only active jobs (2), Updates badge shows cached upgrades.
    const activityLink = screen.getByRole("link", { name: /Активность/ });
    expect(within(activityLink).getByText("2")).toBeInTheDocument();
    const updatesLink = screen.getByRole("link", { name: /Обновления/ });
    expect(within(updatesLink).getByText("2")).toBeInTheDocument();
    const installedLink = screen.getByRole("link", { name: /Установленные/ });
    expect(within(installedLink).queryByText(/\d/)).not.toBeInTheDocument();

    // Provider indicator: ready provider with name and version.
    const providerLink = screen.getByRole("link", { name: "Провайдер: Fake Provider — Готов" });
    expect(providerLink).toHaveAttribute("href", "/sources");
    expect(within(providerLink).getByText(/Готов · 1\.0\.0/)).toBeInTheDocument();

    // Job dock surfaces the active jobs (Russian display title, not persisted English).
    expect(screen.getByText("Активные задачи: 2")).toBeInTheDocument();
    expect(screen.getByText(/Установка Git\.Git · 25%/)).toBeInTheDocument();
    expect(screen.queryByText(/Install Git\.Git/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Открыть" })).toBeInTheDocument();
  });

  it("shows the short provider name for winget and keeps the full name in title/aria-label", () => {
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
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    renderLayout();

    const providerLink = screen.getByRole("link", {
      name: "Провайдер: Windows Package Manager — Готов",
    });
    expect(providerLink).toHaveAttribute("href", "/sources");
    expect(providerLink).toHaveAttribute("title", "Windows Package Manager 1.30.320");
    // Not truncated: the short id is displayed, the full name is the tooltip.
    const name = within(providerLink).getByText("winget");
    expect(name).toHaveAttribute("title", "Windows Package Manager");
    expect(within(providerLink).getByText("Готов · 1.30.320")).toBeInTheDocument();
    expect(within(providerLink).queryByText(/Windows Package/)).not.toBeInTheDocument();
  });

  it("hides the helper indicator while the helper is inactive", () => {
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1 }));
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    const { container } = renderLayout();

    expect(container.querySelector(".helper-indicator")).toBeNull();
  });

  it("shows the active helper indicator with a human tooltip and no versions or pid", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        seq: 1,
        helper_state: {
          state: "active",
          version: "0.1.0",
          winget_version: "1.30.320",
          pid: 4242,
        },
      }),
    );
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    renderLayout();

    const link = screen.getByRole("link", { name: /Помощник готов/ });
    expect(link).toHaveAttribute("href", "/sources");
    expect(link).toHaveAttribute(
      "title",
      "Помощник повышения прав запущен и готов к операциям с правами администратора.",
    );
    expect(link.getAttribute("title")).not.toMatch(/PID|winget|0\.1\.0/);
    expect(within(link).queryByText("0.1.0")).not.toBeInTheDocument();
    // The provider card is still rendered alongside the helper row.
    expect(screen.getByRole("link", { name: "Провайдер: Fake Provider — Готов" })).toBeInTheDocument();
  });

  it("shows a spinner for starting and a warning with the message for unavailable helper", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({ seq: 1, helper_state: { state: "starting" } }),
    );
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    const first = renderLayout();
    const starting = screen.getByRole("link", { name: /Запуск помощника…/ });
    expect(starting).toHaveAttribute("href", "/sources");
    expect(starting.querySelector(".spinner")).not.toBeNull();
    first.unmount();

    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        seq: 1,
        helper_state: {
          state: "unavailable",
          code: "helper_not_found",
          message: "win-package-hub-helper.exe not found",
        },
      }),
    );
    renderLayout();
    const unavailable = screen.getByRole("link", { name: /Помощник недоступен/ });
    expect(unavailable).toHaveAttribute("href", "/sources");
    expect(unavailable).toHaveAttribute(
      "title",
      "win-package-hub-helper.exe не найден рядом с приложением. Пересоберите или переустановите win-package-hub.",
    );
    expect(unavailable.textContent).not.toContain("helper_not_found");
    expect(unavailable).not.toHaveTextContent("helper_not_found");
    expect(unavailable.querySelector(".helper-indicator__icon")).not.toBeNull();
  });

  it("shows waiting_for_elevation in the job dock with status, spinner and warning progress", () => {
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1 }));
    useJobsStore.getState().hydrate(
      makeSnapshot({
        seq: 1,
        active_jobs: [
          makeJob({
            id: "job-wait",
            state: "waiting_for_elevation",
            execution: "elevated",
            revision: 2,
            title: "Install Git.Git",
          }),
        ],
      }),
    );
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    renderLayout();

    const dock = screen.getByRole("region", { name: "Активность" });
    expect(within(dock).getByText("Ожидание подтверждения UAC…")).toBeInTheDocument();
    expect(within(dock).getByText("Установка Git.Git")).toBeInTheDocument();
    expect(within(dock).queryByText("Install Git.Git")).not.toBeInTheDocument();
    expect(dock.querySelector(".spinner")).not.toBeNull();
    const progress = within(dock).getByRole("progressbar");
    expect(progress.className).toContain("progress--indeterminate");
    expect(progress.className).toContain("progress--warning");
  });

  it("renders the SIGNAL brand mark and tagline without a section label", () => {
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1 }));
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    const { container } = renderLayout();

    const brand = container.querySelector<HTMLElement>(".sidebar__brand");
    expect(brand).not.toBeNull();
    expect(brand).toHaveTextContent("win-package-hub");
    expect(brand).toHaveTextContent("менеджер пакетов");
    expect(container.querySelector(".sidebar__section-label")).toBeNull();
    expect(screen.queryByText("Рабочее пространство")).not.toBeInTheDocument();

    const mark = brand?.querySelector(".brand-mark");
    expect(mark).not.toBeNull();
    expect(mark?.querySelector("svg.brand-mark__svg")).not.toBeNull();
    // SIGNAL parcel mark: three facets of the isometric cube (black cube on a lime tile).
    expect(mark?.querySelector(".brand-mark__top")).not.toBeNull();
    expect(mark?.querySelector(".brand-mark__left")).not.toBeNull();
    expect(mark?.querySelector(".brand-mark__right")).not.toBeNull();
    expect(mark?.querySelectorAll("polygon")).toHaveLength(3);
    expect(mark?.querySelector("path, circle")).toBeNull();
  });

  it("shows a red provider indicator with a reason tooltip when the provider is unavailable", () => {
    useSessionStore.getState().hydrateFromSnapshot(
      makeSnapshot({
        seq: 1,
        providers: [
          makeProvider({
            status: {
              state: "unavailable",
              reason: "app_installer_missing",
              details: "COM server is not registered",
            },
          }),
        ],
      }),
    );
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    renderLayout();

    const providerLink = screen.getByRole("link", { name: "Провайдер: fake — Недоступен" });
    expect(providerLink).toHaveAttribute(
      "title",
      "fake: App Installer (winget) не установлен или не зарегистрирован. — Установите или обновите App Installer из Microsoft Store и нажмите «Проверить снова».",
    );
    expect(providerLink.getAttribute("title")).not.toContain("COM server is not registered");
    expect(within(providerLink).getByText("Недоступен")).toBeInTheDocument();
    // No active jobs → no job dock.
    expect(screen.queryByRole("button", { name: "Открыть" })).not.toBeInTheDocument();
  });
});
