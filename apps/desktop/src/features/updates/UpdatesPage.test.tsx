import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { UpgradeCandidateDto } from "../../bindings";
import { api } from "../../lib/ipc";
import { useJobsStore } from "../../stores/jobs";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import {
  makeBatch,
  makeCapabilities,
  makeJob,
  makeProvider,
  makeSnapshot,
  makeSubmitResult,
  makeUpgrade,
} from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { UpdatesPage } from "./UpdatesPage";

const ghostTrap = makeUpgrade({
  package: { provider: "winget", id: "PaperCutSoftware.GhostTrap", source: "winget" },
  name: "Ghost Trap",
  publisher: "PaperCut Software Int. Pty. Ltd.",
  installed_version: "Unknown",
  available_version: "1.6.10.08",
  scope: "unknown",
});

const intellij = makeUpgrade({
  package: { provider: "winget", id: "JetBrains.IntelliJIDEA.Community", source: "winget" },
  name: "IntelliJ IDEA Community Edition",
  publisher: "JetBrains s.r.o.",
  installed_version: "< 2025.2.2",
  available_version: "2025.3",
  scope: "machine",
});

const githubCli = makeUpgrade({
  package: { provider: "winget", id: "GitHub.cli", source: "winget" },
  name: "GitHub CLI",
  publisher: "GitHub, Inc.",
  installed_version: "2.102.0",
  available_version: "2.108.0",
  scope: "user",
});

function makeUpgradeAllResult() {
  const job = makeJob({
    id: "job-upgrade-all",
    provider: "winget",
    action: "upgrade",
    title: "Upgrade all packages",
    batch_id: "batch-upgrade-all",
  });
  const batch = makeBatch({
    id: "batch-upgrade-all",
    provider: "winget",
    job_ids: [job.id],
    total: 3,
  });
  return makeSubmitResult({ job, batch });
}

beforeEach(() => {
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
          capabilities: makeCapabilities({ export_import: false, source_management: false }),
        }),
      ],
    }),
  );
});

describe("UpdatesPage on real winget-style data", () => {
  it("renders Unknown and non-standard version strings readably", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([ghostTrap, intellij, githubCli]);

    renderWithProviders(<UpdatesPage />);

    expect(await screen.findByText("Доступно обновлений: 3")).toBeInTheDocument();
    expect(screen.getByText("Выбрано: 3")).toBeInTheDocument();

    const ghostRow = within(screen.getByText("Ghost Trap").closest("li") as HTMLElement);
    expect(ghostRow.getByText("версия неизвестна")).toBeInTheDocument();
    expect(ghostRow.queryByText("Unknown")).not.toBeInTheDocument();
    // Raw values stay available in the tooltip.
    expect(ghostRow.getByTitle("Unknown → 1.6.10.08")).toBeInTheDocument();
    expect(ghostRow.getByText("1.6.10.08")).toBeInTheDocument();
    // Unknown scope is not rendered as a badge at all.
    expect(ghostRow.queryByText("Неизвестно")).not.toBeInTheDocument();

    const intellijRow = within(
      screen.getByText("IntelliJ IDEA Community Edition").closest("li") as HTMLElement,
    );
    expect(intellijRow.getByText("< 2025.2.2")).toBeInTheDocument();
    expect(intellijRow.getByText("2025.3")).toBeInTheDocument();
    expect(intellijRow.getByText("Для всех")).toBeInTheDocument();

    const githubRow = within(screen.getByText("GitHub CLI").closest("li") as HTMLElement);
    expect(githubRow.getByText("Для пользователя")).toBeInTheDocument();

    expect(screen.getAllByRole("checkbox")).toHaveLength(3);
    for (const checkbox of screen.getAllByRole("checkbox")) {
      expect(checkbox).toBeChecked();
    }
  });

  it("hides the scope cell when every upgrade has unknown scope", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([ghostTrap]);

    renderWithProviders(<UpdatesPage />);

    expect(await screen.findByText("Доступно обновлений: 1")).toBeInTheDocument();
    expect(screen.queryByText("Неизвестно")).not.toBeInTheDocument();
    expect(screen.queryByText("Для всех")).not.toBeInTheDocument();
    expect(screen.queryByText("Для пользователя")).not.toBeInTheDocument();
    expect(document.querySelector(".update-list")).toHaveClass("update-list--no-scope");
  });

  it("submits upgrade_all with the selected target refs", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([ghostTrap, intellij, githubCli]);
    const submitSpy = vi.spyOn(api, "submitJob").mockResolvedValue(makeUpgradeAllResult());

    renderWithProviders(<UpdatesPage />);
    await screen.findByText("Доступно обновлений: 3");

    // Uncheck Ghost Trap: only the other two remain selected.
    fireEvent.click(screen.getByRole("checkbox", { name: /Ghost Trap/ }));
    expect(screen.getByText("Выбрано: 2")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Обновить выбранные (2)" }));
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenLastCalledWith({
      action: "upgrade_all",
      provider: "winget",
      targets: [intellij.package, githubCli.package],
    });
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "success",
        title: "Запущено обновление: 2",
      }),
    );
    expect(Object.keys(useJobsStore.getState().batchesById)).toContain("batch-upgrade-all");
  });

  it("submits upgrade_all with targets: null for 'Обновить всё'", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([ghostTrap, intellij, githubCli]);
    const submitSpy = vi.spyOn(api, "submitJob").mockResolvedValue(
      makeSubmitResult({ job: makeJob({ id: "job-upgrade-all", action: "upgrade" }) }),
    );

    renderWithProviders(<UpdatesPage />);
    await screen.findByText("Доступно обновлений: 3");

    fireEvent.click(screen.getByRole("button", { name: "Обновить всё" }));
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenLastCalledWith({
      action: "upgrade_all",
      provider: "winget",
      targets: null,
    });
  });

  it("supports clearing and selecting all candidates", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([ghostTrap, intellij, githubCli]);

    renderWithProviders(<UpdatesPage />);
    await screen.findByText("Доступно обновлений: 3");

    fireEvent.click(screen.getByRole("button", { name: "Снять выбор" }));
    expect(screen.getByText("Выбрано: 0")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Обновить выбранные" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Обновить всё" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "Выбрать все" }));
    expect(screen.getByText("Выбрано: 3")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Обновить выбранные (3)" })).toBeEnabled();
  });

  it("shows the empty state when winget reports no upgrades", async () => {
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<UpdatesPage />);

    expect(await screen.findByText("Всё обновлено")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Обновить всё" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Обновить выбранные" })).toBeDisabled();
  });

  it("shows loading feedback while upgrades are fetched", async () => {
    let resolveUpgrades: (value: UpgradeCandidateDto[]) => void = () => undefined;
    vi.spyOn(api, "listUpgrades").mockReturnValue(
      new Promise<UpgradeCandidateDto[]>((resolve) => {
        resolveUpgrades = resolve;
      }),
    );

    renderWithProviders(<UpdatesPage />);
    expect(screen.getByText("Проверка обновлений занимает несколько секунд…")).toBeInTheDocument();

    resolveUpgrades([githubCli]);
    expect(await screen.findByText("Доступно обновлений: 1")).toBeInTheDocument();
  });

  it("shows a mapped error with retry when upgrades fail to load", async () => {
    const spy = vi
      .spyOn(api, "listUpgrades")
      .mockRejectedValueOnce({
        code: "timeout",
        message: "operation `upgrades` timed out",
        retryable: true,
      })
      .mockResolvedValueOnce([githubCli]);

    renderWithProviders(<UpdatesPage />);

    expect(
      await screen.findByText("Не удалось загрузить список обновлений"),
    ).toBeInTheDocument();
    expect(screen.getByText("Превышено время ожидания")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Повторить" }));

    expect(await screen.findByText("Доступно обновлений: 1")).toBeInTheDocument();
    expect(spy).toHaveBeenCalledTimes(2);
  });
});
