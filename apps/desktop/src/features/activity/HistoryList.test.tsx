import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { fakeRef, makeJob, makeSettings, makeSnapshot, makeSubmitResult } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { HistoryList } from "./HistoryList";

describe("HistoryList error actions", () => {
  it("offers elevated retry and helper_lost refresh actions in expanded history rows", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings: makeSettings() }));

    const elevatedFailure = makeJob({
      id: "hist-elev",
      action: "install",
      title: "Install Git.Git",
      state: "failed",
      execution: "local",
      target: fakeRef("Git.Git"),
      error: { code: "requires_elevation", message: "requires admin", retryable: false },
    });
    const lostJob = makeJob({
      id: "hist-lost",
      action: "upgrade",
      title: "Upgrade Mozilla.Firefox",
      state: { interrupted: { reason: "helper_lost" } },
      execution: "elevated",
      target: fakeRef("Mozilla.Firefox"),
      error: {
        code: "interrupted.helper_lost",
        message: "helper pipe closed",
        retryable: false,
      },
    });
    vi.spyOn(api, "listHistory").mockResolvedValue({ items: [elevatedFailure, lostJob], total: 2 });
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: makeJob({ id: "hist-new", execution: "elevated" }) }));

    renderWithProviders(<HistoryList />, { withRouter: false });

    const installTitle = await screen.findByText("Установка Git.Git");
    await user.click(installTitle.closest("button") as HTMLButtonElement);
    const retryButton = await screen.findByRole("button", {
      name: "Повторить от имени администратора",
    });
    await user.click(retryButton);
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        action: "install",
        package: fakeRef("Git.Git"),
        scope: "machine",
        version: null,
      }),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Операция отправлена с правами администратора",
    });

    const lostTitle = screen.getByText("Обновление Mozilla.Firefox");
    await user.click(lostTitle.closest("button") as HTMLButtonElement);
    const lostRow = lostTitle.closest("li") as HTMLElement;
    expect(
      within(lostRow).getByText("Операция могла прерваться — проверьте установленные пакеты."),
    ).toBeInTheDocument();
    expect(
      within(lostRow).getByRole("button", { name: "Проверить установленные" }),
    ).toBeInTheDocument();
    expect(
      within(lostRow).queryByRole("button", { name: "Повторить" }),
    ).not.toBeInTheDocument();
  });

  it("offers an agreements retry for package agreements and explains source agreements", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings: makeSettings() }));

    const target = fakeRef("7zip.7zip", "winget", "winget");
    const packageJob = makeJob({
      id: "hist-agreements-package",
      action: "upgrade",
      title: "Upgrade 7zip.7zip",
      state: "failed",
      execution: "local",
      target,
      error: {
        code: "agreements_required",
        message: "package agreements not accepted",
        retryable: false,
        details: { agreements_required: { kind: "package", package: target, source_id: null } },
      },
    });
    const sourceJob = makeJob({
      id: "hist-agreements-source",
      action: "install",
      title: "Install Store App",
      target: null,
      state: "failed",
      execution: "local",
      error: {
        code: "agreements_required",
        message: "source agreements not accepted",
        retryable: false,
        details: { agreements_required: { kind: "source", package: null, source_id: "msstore" } },
      },
    });
    vi.spyOn(api, "listHistory").mockResolvedValue({ items: [packageJob, sourceJob], total: 2 });
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: makeJob({ id: "hist-new", action: "upgrade" }) }));

    renderWithProviders(<HistoryList />, { withRouter: false });

    const packageTitle = await screen.findByText("Обновление 7zip.7zip");
    await user.click(packageTitle.closest("button") as HTMLButtonElement);
    const retryButton = await screen.findByRole("button", {
      name: "Повторить с принятием соглашений",
    });
    await user.click(retryButton);
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        action: "upgrade",
        package: target,
        scope: "any",
        version: null,
        accept_package_agreements: true,
      }),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Операция отправлена с принятыми условиями",
    });

    const sourceTitle = screen.getByText("Установка Store App");
    await user.click(sourceTitle.closest("button") as HTMLButtonElement);
    const sourceRow = sourceTitle.closest("li") as HTMLElement;
    expect(
      within(sourceRow).getByText(
        "Требуется принять соглашения источника — откройте раздел «Источники».",
      ),
    ).toBeInTheDocument();
    expect(
      within(sourceRow).queryByRole("button", { name: "Повторить с принятием соглашений" }),
    ).not.toBeInTheDocument();
  });

  it("shows human details without dev fields and exposes the log/technical details only for unsuccessful jobs", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings: makeSettings() }));

    const succeeded = makeJob({
      id: "hist-ok",
      action: "install",
      title: "Install Git.Git",
      target: fakeRef("Git.Git"),
      state: "succeeded",
      started_at: "2026-12-31T10:00:00Z",
      finished_at: "2026-12-31T10:00:07Z",
      outcome: { installed_version: "2.47.1", reboot_required: false, already_satisfied: false },
    });
    const failed = makeJob({
      id: "hist-fail",
      action: "install",
      title: "Install 7zip.7zip",
      target: fakeRef("7zip.7zip"),
      state: "failed",
      started_at: "2026-12-31T10:01:00Z",
      finished_at: "2026-12-31T10:01:04Z",
      error: { code: "download_failed", message: "HTTP 503", retryable: true },
    });
    vi.spyOn(api, "listHistory").mockResolvedValue({ items: [succeeded, failed], total: 2 });
    const logSpy = vi.spyOn(api, "getJobLog").mockResolvedValue("Downloading 7zip...\n");

    renderWithProviders(<HistoryList />, { withRouter: false });

    const okTitle = await screen.findByText("Установка Git.Git");
    const okRow = okTitle.closest("li") as HTMLElement;
    await user.click(okTitle.closest("button") as HTMLButtonElement);
    expect(within(okRow).getByText("Установленная версия: 2.47.1")).toBeInTheDocument();
    const okDetails = okRow.querySelector(".job-details") as HTMLElement;
    expect(okDetails).not.toBeNull();
    expect(within(okDetails).getByText("Выполнено")).toBeInTheDocument();
    expect(within(okDetails).getByText("Статус")).toBeInTheDocument();
    expect(within(okDetails).getByText("Начата")).toBeInTheDocument();
    expect(within(okDetails).getByText("Длительность")).toBeInTheDocument();
    expect(within(okRow).queryByRole("button", { name: /журнал/i })).not.toBeInTheDocument();
    expect(okRow.textContent).not.toContain("hist-ok");
    expect(okRow.textContent).not.toContain("fake");
    expect(logSpy).not.toHaveBeenCalled();

    const failTitle = screen.getByText("Установка 7zip.7zip");
    const failRow = failTitle.closest("li") as HTMLElement;
    // Summary shows the human error title instead of the raw code.
    expect(within(failRow).getAllByText("Не удалось загрузить установщик").length).toBeGreaterThan(0);
    expect(failRow.textContent).not.toContain("download_failed");

    await user.click(failTitle.closest("button") as HTMLButtonElement);
    const tech = failRow.querySelector("details.tech-details") as HTMLElement | null;
    expect(tech).not.toBeNull();
    expect(tech).not.toHaveAttribute("open");
    expect(within(tech as HTMLElement).getByText("download_failed")).toBeInTheDocument();
    expect(within(tech as HTMLElement).getByText("HTTP 503")).toBeInTheDocument();

    await user.click(within(failRow).getByRole("button", { name: "Показать журнал" }));
    await waitFor(() => expect(logSpy).toHaveBeenCalledWith("hist-fail", 32768));
    expect(await within(failRow).findByText(/Downloading 7zip/)).toBeInTheDocument();
    expect(within(failRow).getByRole("button", { name: "Скрыть журнал" })).toBeInTheDocument();
  });
});
