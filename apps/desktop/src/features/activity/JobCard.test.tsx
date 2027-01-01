import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useJobsStore } from "../../stores/jobs";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { fakeRef, makeJob, makeSettings, makeSnapshot, makeSubmitResult } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { JobCard } from "./JobCard";

describe("JobCard", () => {
  it("shows a mapped error for a retryable failed job and retries it", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-failed",
      state: "failed",
      revision: 4,
      error: {
        code: "download_failed",
        message: "HTTP 503 while downloading installer",
        retryable: true,
      },
    });
    const retriedJob = makeJob({
      id: "job-retried",
      state: "queued",
      revision: 1,
      title: "Install Git.Git",
    });
    const retrySpy = vi
      .spyOn(api, "retryJob")
      .mockResolvedValue(makeSubmitResult({ job: retriedJob }));

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    const alert = screen.getByRole("alert");
    expect(within(alert).getByText("Не удалось загрузить установщик")).toBeInTheDocument();
    expect(within(alert).getByText(/Проверьте подключение к сети/)).toBeInTheDocument();
    // Raw code and diagnostic live only in the collapsed technical details.
    expect(alert.querySelector(".code-chip")).toBeNull();
    const tech = alert.querySelector("details.tech-details") as HTMLElement | null;
    expect(tech).not.toBeNull();
    expect(tech).not.toHaveAttribute("open");
    expect(within(tech as HTMLElement).getByText("Технические подробности")).toBeInTheDocument();
    expect(within(tech as HTMLElement).getByText("download_failed")).toBeInTheDocument();
    expect(
      within(tech as HTMLElement).getByText("HTTP 503 while downloading installer"),
    ).toBeInTheDocument();

    // Terminal jobs cannot be cancelled; retryable ones offer "Повторить".
    expect(screen.queryByRole("button", { name: "Отменить" })).not.toBeInTheDocument();
    const retryButton = screen.getByRole("button", { name: "Повторить" });
    await user.click(retryButton);

    await waitFor(() => expect(retrySpy).toHaveBeenCalledWith("job-failed"));
    await waitFor(() =>
      expect(useJobsStore.getState().jobsById["job-retried"]).toEqual(retriedJob),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Задача перезапущена",
    });
  });

  it("hides the retry button for non-retryable failures", () => {
    const job = makeJob({
      id: "job-policy",
      state: "failed",
      error: { code: "blocked_by_policy", message: "blocked", retryable: false },
    });
    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Операция заблокирована политикой")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Отменить" })).not.toBeInTheDocument();
  });

  it("renders deterministic progress and cancels a running job", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-running",
      state: "running",
      revision: 3,
      progress: {
        phase: "downloading",
        fraction: 0.4,
        bytes: 1024,
        total: 4096,
        message: "Downloading Git installer",
        updated_at: "2026-12-31T10:00:02Z",
      },
    });
    const cancelling = makeJob({
      id: "job-running",
      state: "cancelling",
      revision: 4,
      progress: job.progress,
    });
    const cancelSpy = vi.spyOn(api, "cancelJob").mockResolvedValue(cancelling);

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    const progressbar = screen.getByRole("progressbar");
    expect(progressbar).toHaveAttribute("aria-valuenow", "40");
    expect(screen.getByText("40%")).toBeInTheDocument();
    expect(screen.getByText("Downloading Git installer")).toBeInTheDocument();
    expect(screen.getByText("1,0 КБ / 4,0 КБ")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Отменить" }));
    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("job-running"));
    await waitFor(() =>
      expect(useJobsStore.getState().jobsById["job-running"]?.state).toBe("cancelling"),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Запрос на отмену отправлен",
    });
  });

  it("renders an indeterminate bar for running jobs without a fraction", () => {
    const job = makeJob({ id: "job-indeterminate", state: "running" });
    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    const progressbar = screen.getByRole("progressbar");
    expect(progressbar).not.toHaveAttribute("aria-valuenow");
    expect(progressbar.className).toContain("progress--indeterminate");
    expect(screen.getByRole("button", { name: "Отменить" })).toBeInTheDocument();
  });

  it("offers an elevated retry for a local requires_elevation failure and submits a machine job", async () => {
    const user = userEvent.setup();
    const settings = makeSettings();
    settings.install.default_mode = "silent";
    settings.install.accept_package_agreements = true;
    settings.install.skip_dependencies = true;
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings }));

    const target = fakeRef("Git.Git", "winget", "winget");
    const job = makeJob({
      id: "job-elevate",
      action: "install",
      state: "failed",
      execution: "local",
      target,
      error: { code: "requires_elevation", message: "requires admin", retryable: false },
    });
    const elevatedJob = makeJob({
      id: "job-elevated",
      action: "install",
      state: "queued",
      execution: "elevated",
      target,
    });
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: elevatedJob }));
    const retrySpy = vi.spyOn(api, "retryJob");

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Нужны права администратора")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
    const button = screen.getByRole("button", { name: "Повторить от имени администратора" });
    expect(button).toHaveAttribute("title", expect.stringContaining("текущие настройки по умолчанию"));

    await user.click(button);
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(retrySpy).not.toHaveBeenCalled();
    expect(submitSpy).toHaveBeenCalledWith({
      action: "install",
      package: target,
      version: null,
      scope: "machine",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
    await waitFor(() => expect(useJobsStore.getState().jobsById["job-elevated"]).toEqual(elevatedJob));
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Операция отправлена с правами администратора",
    });
  });

  it("shows a conflict toast when the elevated retry is rejected", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-elevate-conflict",
      state: "failed",
      execution: "local",
      error: { code: "requires_elevation", message: "requires admin", retryable: false },
    });
    vi.spyOn(api, "submitJob").mockRejectedValue({
      code: "conflict",
      message: "already running",
      retryable: false,
    });

    renderWithProviders(<JobCard job={job} />, { withRouter: false });
    await user.click(screen.getByRole("button", { name: "Повторить от имени администратора" }));

    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({ kind: "error" }),
    );
    const description = useUiStore.getState().toasts.at(-1)?.description ?? "";
    expect(description).toMatch(/Конфликт с другой операцией/);
    expect(description).toMatch(/Дождитесь завершения активной операции/);
    expect(description).not.toContain("conflict");
  });

  it("does not offer an elevated retry when a job without target fails with requires_elevation", () => {
    const job = makeJob({
      id: "job-elevate-no-target",
      state: "failed",
      execution: "local",
      target: null,
      error: { code: "requires_elevation", message: "requires admin", retryable: false },
    });
    renderWithProviders(<JobCard job={job} />, { withRouter: false });
    expect(
      screen.queryByRole("button", { name: "Повторить от имени администратора" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
  });

  it("explains requires_elevation on an elevated job without offering a retry button", () => {
    const job = makeJob({
      id: "job-elevated-requires",
      state: "failed",
      execution: "elevated",
      error: { code: "requires_elevation", message: "requires admin", retryable: false },
    });
    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Нужны права администратора")).toBeInTheDocument();
    expect(
      screen.getByText(/Операция уже выполнялась с правами администратора/),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Повторить от имени администратора" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Повторить с правами администратора" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
  });

  it("offers a machine-scope retry when UAC was declined for an elevated job", async () => {
    const user = userEvent.setup();
    const target = fakeRef("7zip.7zip");
    const job = makeJob({
      id: "job-uac-declined",
      action: "install",
      state: "failed",
      execution: "elevated",
      target,
      error: { code: "helper_uac_declined", message: "UAC declined", retryable: false },
    });
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: makeJob({ id: "job-again", execution: "elevated" }) }));

    renderWithProviders(<JobCard job={job} />, { withRouter: false });
    expect(screen.getByText("Подтверждение UAC отклонено")).toBeInTheDocument();
    expect(screen.getByText(/Запрос UAC был отклонён/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Повторить с правами администратора" }));
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith(
      expect.objectContaining({ action: "install", package: target, scope: "machine", version: null }),
    );
  });

  it("keeps the regular retry for retryable elevated helper failures", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-helper-timeout",
      state: "failed",
      execution: "elevated",
      error: { code: "helper_connect_timeout", message: "timed out waiting for helper", retryable: true },
    });
    const retried = makeJob({ id: "job-retried-helper", execution: "elevated", state: "queued" });
    const retrySpy = vi
      .spyOn(api, "retryJob")
      .mockResolvedValue(makeSubmitResult({ job: retried }));
    const submitSpy = vi.spyOn(api, "submitJob");

    renderWithProviders(<JobCard job={job} />, { withRouter: false });
    expect(screen.getByText("Помощник не ответил вовремя")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Повторить с правами администратора" }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Повторить" }));
    await waitFor(() => expect(retrySpy).toHaveBeenCalledWith("job-helper-timeout"));
    expect(submitSpy).not.toHaveBeenCalled();
  });

  it("explains helper_lost, hides retry and refreshes installed/upgrades on demand", async () => {
    const user = userEvent.setup();
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot());
    const job = makeJob({
      id: "job-lost",
      state: { interrupted: { reason: "helper_lost" } },
      execution: "elevated",
      revision: 5,
      error: {
        code: "interrupted.helper_lost",
        message: "helper pipe closed",
        retryable: false,
      },
    });
    vi.spyOn(api, "listInstalled").mockResolvedValue([]);
    vi.spyOn(api, "listUpgrades").mockResolvedValue([]);

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    const alert = screen.getByRole("alert");
    expect(within(alert).getByText("Задача прервана")).toBeInTheDocument();
    expect(within(alert).getByText(/Связь с помощником .*повышенными правами потеряна/)).toBeInTheDocument();
    expect(within(alert).getByText("Операция могла прерваться — проверьте установленные пакеты.")).toBeInTheDocument();
    // Interrupted jobs stay human-only: no raw code and no technical details block.
    expect(alert.textContent).not.toContain("interrupted.helper_lost");
    expect(alert.querySelector("details.tech-details")).toBeNull();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
    expect(screen.getByText("Прервано")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Проверить установленные" }));
    await waitFor(() =>
      expect(api.listInstalled).toHaveBeenCalledWith({ provider: "fake", force: true }),
    );
    expect(api.listUpgrades).toHaveBeenCalledWith({ provider: "fake", force: true });
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "success",
        title: "Списки установленных пакетов и обновлений обновлены",
      }),
    );
  });

  it("renders waiting_for_elevation with UAC hint, spinner, indeterminate progress and cancel", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-waiting",
      state: "waiting_for_elevation",
      execution: "elevated",
      revision: 2,
    });
    const cancelling = makeJob({
      id: "job-waiting",
      state: "cancelling",
      execution: "elevated",
      revision: 3,
    });
    const cancelSpy = vi.spyOn(api, "cancelJob").mockResolvedValue(cancelling);

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Ожидает подтверждения прав")).toBeInTheDocument();
    const badge = screen.getByText("Ожидает подтверждения прав").closest(".badge");
    expect(badge?.querySelector(".spinner")).not.toBeNull();
    expect(
      screen.getByText(/Подтвердите запрос контроля учётных записей \(UAC\) в появившемся окне/),
    ).toBeInTheDocument();
    const progressbar = screen.getByRole("progressbar");
    expect(progressbar).not.toHaveAttribute("aria-valuenow");
    expect(progressbar.className).toContain("progress--indeterminate");
    expect(progressbar.className).toContain("progress--warning");

    const cancelButton = screen.getByRole("button", { name: "Отменить" });
    await user.click(cancelButton);
    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("job-waiting"));
    await waitFor(() =>
      expect(useJobsStore.getState().jobsById["job-waiting"]?.state).toBe("cancelling"),
    );
  });

  it("shows the outcome for a succeeded job without a log button or technical details", () => {
    const job = makeJob({
      id: "job-done",
      state: "succeeded",
      revision: 5,
      started_at: "2026-12-31T10:00:00Z",
      finished_at: "2026-12-31T10:00:05Z",
      outcome: { installed_version: "2.47.1", reboot_required: false, already_satisfied: false },
    });
    renderWithProviders(<JobCard job={job} showDetails />, { withRouter: false });

    expect(screen.getByText(/Установленная версия: 2\.47\.1/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Лог/ })).not.toBeInTheDocument();
    expect(screen.getByText("Статус")).toBeInTheDocument();
    expect(screen.getByText("Начата")).toBeInTheDocument();
    expect(screen.getByText("Длительность")).toBeInTheDocument();
    expect(screen.queryByText(/Идентификатор задачи/)).not.toBeInTheDocument();
  });

  it("opens the log panel on demand for an unsuccessful job and loads the log tail", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-failed-log",
      state: "failed",
      revision: 5,
      error: { code: "installer_failed", message: "msi exited 1603", retryable: false },
    });
    const logSpy = vi
      .spyOn(api, "getJobLog")
      .mockResolvedValue("Installing Git.Git...\nDone\n");

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.queryByText("Installing Git.Git...\nDone\n")).not.toBeInTheDocument();
    expect(logSpy).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Лог" }));

    await waitFor(() => expect(logSpy).toHaveBeenCalledWith("job-failed-log", 32768));
    expect(await screen.findByText(/Installing Git\.Git\.\.\./)).toBeInTheDocument();
    const hide = screen.getByRole("button", { name: "Скрыть" });
    expect(hide).toHaveAttribute("aria-expanded", "true");

    await user.click(hide);
    await waitFor(() =>
      expect(screen.queryByText(/Installing Git\.Git\.\.\./)).not.toBeInTheDocument(),
    );
  });

  it("offers an agreements retry for package agreements_required failures", async () => {
    const user = userEvent.setup();
    const settings = makeSettings();
    settings.install.default_scope = "user";
    settings.install.default_mode = "silent";
    settings.install.accept_package_agreements = false;
    settings.install.skip_dependencies = true;
    useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings }));

    const target = fakeRef("7zip.7zip", "winget", "winget");
    const job = makeJob({
      id: "job-agreements",
      action: "install",
      state: "failed",
      execution: "local",
      target,
      title: "Install 7zip.7zip",
      error: {
        code: "agreements_required",
        message: "package agreements not accepted",
        retryable: false,
        details: { agreements_required: { kind: "package", package: target, source_id: null } },
      },
    });
    const newJob = makeJob({
      id: "job-agreements-retry",
      action: "install",
      state: "queued",
      target,
      title: "Install 7zip.7zip",
    });
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: newJob }));
    const retrySpy = vi.spyOn(api, "retryJob");

    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Нужно принять условия")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
    const button = screen.getByRole("button", { name: "Повторить с принятием соглашений" });
    expect(button).toHaveAttribute("title", expect.stringContaining("принятыми условиями пакета"));

    await user.click(button);
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(retrySpy).not.toHaveBeenCalled();
    expect(submitSpy).toHaveBeenCalledWith({
      action: "install",
      package: target,
      version: null,
      scope: "user",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
    await waitFor(() =>
      expect(useJobsStore.getState().jobsById["job-agreements-retry"]).toEqual(newJob),
    );
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Операция отправлена с принятыми условиями",
    });
  });

  it("explains source agreements_required without offering a retry button", () => {
    const job = makeJob({
      id: "job-agreements-source",
      action: "install",
      state: "failed",
      execution: "local",
      error: {
        code: "agreements_required",
        message: "source agreements not accepted",
        retryable: false,
        details: { agreements_required: { kind: "source", package: null, source_id: "msstore" } },
      },
    });
    renderWithProviders(<JobCard job={job} />, { withRouter: false });

    expect(screen.getByText("Нужно принять условия")).toBeInTheDocument();
    expect(
      screen.getByText("Требуется принять соглашения источника — откройте раздел «Источники»."),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Повторить с принятием соглашений" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Повторить" })).not.toBeInTheDocument();
  });

  it("renders the Russian job title and action-aware installing/finalizing phases", () => {
    const uninstall = makeJob({
      id: "job-uninstall-phase",
      action: "uninstall",
      target: fakeRef("7zip.7zip"),
      title: "Uninstall 7zip.7zip",
      state: "running",
      progress: { phase: "installing", fraction: 0.5, updated_at: "2026-12-31T10:00:02Z" },
    });
    const uninstallView = renderWithProviders(<JobCard job={uninstall} />, { withRouter: false });
    expect(screen.getByRole("article", { name: "Удаление 7zip.7zip" })).toBeInTheDocument();
    expect(screen.queryByText("Install 7zip.7zip")).not.toBeInTheDocument();
    expect(uninstallView.container.querySelector(".job-card__progress-meta")).toHaveTextContent(
      "Удаление",
    );
    uninstallView.unmount();

    const upgrade = makeJob({
      id: "job-upgrade-phase",
      action: "upgrade",
      target: fakeRef("Git.Git"),
      title: "Upgrade Git.Git",
      state: "running",
      progress: { phase: "finalizing", fraction: 1, updated_at: "2026-12-31T10:00:03Z" },
    });
    const upgradeView = renderWithProviders(<JobCard job={upgrade} />, { withRouter: false });
    expect(screen.getByRole("article", { name: "Обновление Git.Git" })).toBeInTheDocument();
    expect(upgradeView.container.querySelector(".job-card__progress-meta")).toHaveTextContent(
      "Завершение обновления",
    );
    upgradeView.unmount();

    const install = makeJob({
      id: "job-install-phase",
      action: "install",
      target: fakeRef("Mozilla.Firefox"),
      title: "Install Mozilla.Firefox",
      state: "running",
      progress: { phase: "installing", updated_at: "2026-12-31T10:00:04Z" },
    });
    const installView = renderWithProviders(<JobCard job={install} />, { withRouter: false });
    expect(screen.getByRole("article", { name: "Установка Mozilla.Firefox" })).toBeInTheDocument();
    expect(installView.container.querySelector(".job-card__progress-meta")).toHaveTextContent(
      "Установка",
    );
  });
});
