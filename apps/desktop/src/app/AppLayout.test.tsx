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

    // Job dock surfaces the active jobs.
    expect(screen.getByText("Активные задачи: 2")).toBeInTheDocument();
    expect(screen.getByText(/Install Git\.Git · 25%/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Открыть" })).toBeInTheDocument();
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
      "fake: App Installer (winget) не установлен или не зарегистрирован. — COM server is not registered",
    );
    expect(within(providerLink).getByText("Недоступен")).toBeInTheDocument();
    // No active jobs → no job dock.
    expect(screen.queryByRole("button", { name: "Открыть" })).not.toBeInTheDocument();
  });
});
