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
});
