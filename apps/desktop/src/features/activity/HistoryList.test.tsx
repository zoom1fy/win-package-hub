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

    const installTitle = await screen.findByText("Install Git.Git");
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

    const lostTitle = screen.getByText("Upgrade Mozilla.Firefox");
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
});
