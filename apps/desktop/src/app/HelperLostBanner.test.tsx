import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { JobSnapshotDto } from "../bindings";
import { api } from "../lib/ipc";
import { queryKeys } from "../lib/queryClient";
import { useJobsStore } from "../stores/jobs";
import { useSessionStore } from "../stores/session";
import { useUiStore } from "../stores/ui";
import { fakeRef, makeInstalled, makeJob, makeSnapshot, makeUpgrade } from "../test/fixtures";
import { renderWithProviders } from "../test/render";
import { HelperLostBanner } from "./HelperLostBanner";

function makeLostJob(overrides: Partial<JobSnapshotDto> = {}): JobSnapshotDto {
  return makeJob({
    id: "job-lost",
    title: "Install Git.Git",
    execution: "elevated",
    state: { interrupted: { reason: "helper_lost" } },
    error: {
      code: "interrupted.helper_lost",
      message: "helper pipe closed",
      retryable: false,
    },
    ...overrides,
  });
}

function setup(jobs: JobSnapshotDto[]) {
  useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ seq: 1 }));
  for (const job of jobs) useJobsStore.getState().upsertJob(job);
}

describe("HelperLostBanner", () => {
  it("is not rendered without interrupted.helper_lost jobs", () => {
    setup([
      makeJob({
        id: "job-other",
        state: "failed",
        error: { code: "installer_failed", message: "msi failed", retryable: false },
      }),
    ]);
    renderWithProviders(<HelperLostBanner />, { withRouter: false });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("appears for a helper_lost job and explains that the install may be incomplete", () => {
    setup([makeLostJob()]);
    renderWithProviders(<HelperLostBanner />, { withRouter: false });

    const banner = screen.getByRole("alert");
    expect(within(banner).getByText("Связь с помощником потеряна")).toBeInTheDocument();
    expect(
      within(banner).getByText(/Операция «Установка Git\.Git» могла прерваться — проверьте установленные пакеты/),
    ).toBeInTheDocument();
    expect(within(banner).queryByText(/Install Git\.Git/)).not.toBeInTheDocument();
    expect(within(banner).getByRole("button", { name: "Обновить списки" })).toBeInTheDocument();
    expect(within(banner).getByRole("button", { name: "Перезапустить помощника" })).toBeInTheDocument();
    expect(within(banner).getByRole("button", { name: "Скрыть" })).toBeInTheDocument();
  });

  it("hides the banner on dismiss and remembers the dismissed job id", async () => {
    const user = userEvent.setup();
    setup([makeLostJob()]);
    renderWithProviders(<HelperLostBanner />, { withRouter: false });

    await user.click(screen.getByRole("button", { name: "Скрыть" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(useUiStore.getState().dismissedHelperLostJobIds).toContain("job-lost");

    // A new helper_lost job shows the banner again.
    act(() => {
      useJobsStore.getState().upsertJob(
        makeLostJob({
          id: "job-lost-2",
          action: "upgrade",
          title: "Upgrade Firefox",
          target: fakeRef("Firefox"),
        }),
      );
    });
    const banner = screen.getByRole("alert");
    expect(
      within(banner).getByText(/Операция «Обновление Firefox» могла прерваться/),
    ).toBeInTheDocument();
  });

  it("refreshes installed and upgrades lists ignoring the cache", async () => {
    const user = userEvent.setup();
    setup([makeLostJob()]);
    const installed = [makeInstalled()];
    const upgrades = [makeUpgrade()];
    const installedSpy = vi.spyOn(api, "listInstalled").mockResolvedValue(installed);
    const upgradesSpy = vi.spyOn(api, "listUpgrades").mockResolvedValue(upgrades);
    const { queryClient } = renderWithProviders(<HelperLostBanner />, { withRouter: false });
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    await user.click(screen.getByRole("button", { name: "Обновить списки" }));
    await waitFor(() =>
      expect(installedSpy).toHaveBeenCalledWith({ provider: "fake", force: true }),
    );
    expect(upgradesSpy).toHaveBeenCalledWith({ provider: "fake", force: true });
    await waitFor(() =>
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["installed"] }),
    );
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["upgrades"] });
    expect(queryClient.getQueryData(queryKeys.installed("fake"))).toEqual(installed);
    expect(queryClient.getQueryData(queryKeys.upgrades("fake"))).toEqual(upgrades);
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Списки установленных пакетов и обновлений обновлены",
    });
    // The banner stays visible until dismissed.
    expect(screen.getByRole("alert")).toBeInTheDocument();
  });

  it("reports a refresh failure through a toast", async () => {
    const user = userEvent.setup();
    setup([makeLostJob()]);
    vi.spyOn(api, "listInstalled").mockRejectedValue({
      code: "unavailable",
      message: "provider offline",
      retryable: false,
    });
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<HelperLostBanner />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Обновить списки" }));
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "error",
        title: "Не удалось обновить списки пакетов",
      }),
    );
  });

  it("restarts the helper from the banner", async () => {
    const user = userEvent.setup();
    setup([makeLostJob()]);
    useSessionStore.setState({
      helperState: { state: "unavailable", code: "helper_lost", message: "pipe closed" },
    });
    const restartSpy = vi.spyOn(api, "helperRestart").mockResolvedValue({ state: "inactive" });

    renderWithProviders(<HelperLostBanner />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Перезапустить помощника" }));

    await waitFor(() => expect(restartSpy).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(useSessionStore.getState().helperState).toEqual({ state: "inactive" }),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Помощник перезапущен",
    });
  });

  it("shows the conflict toast when the helper cannot be restarted during an elevated job", async () => {
    const user = userEvent.setup();
    setup([makeLostJob()]);
    vi.spyOn(api, "helperRestart").mockRejectedValue({
      code: "conflict",
      message: "elevated job is active",
      retryable: false,
    });

    renderWithProviders(<HelperLostBanner />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Перезапустить помощника" }));

    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "error",
        title: "Нельзя перезапустить помощника, пока выполняется операция с правами администратора",
      }),
    );
  });
});
