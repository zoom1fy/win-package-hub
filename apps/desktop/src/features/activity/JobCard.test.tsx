import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useJobsStore } from "../../stores/jobs";
import { useUiStore } from "../../stores/ui";
import { makeJob, makeSubmitResult } from "../../test/fixtures";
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
    expect(within(alert).getByText("download_failed")).toBeInTheDocument();
    expect(within(alert).getByText("HTTP 503 while downloading installer")).toBeInTheDocument();
    expect(within(alert).getByText(/Проверьте подключение к сети/)).toBeInTheDocument();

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

  it("opens the log panel on demand and loads the log tail via get_job_log", async () => {
    const user = userEvent.setup();
    const job = makeJob({
      id: "job-done",
      state: "succeeded",
      revision: 5,
      outcome: { installed_version: "2.47.1", reboot_required: false, already_satisfied: false },
    });
    const logSpy = vi
      .spyOn(api, "getJobLog")
      .mockResolvedValue("Installing Git.Git...\nDone\n");

    renderWithProviders(<JobCard job={job} showDetails />, { withRouter: false });

    expect(screen.getByText(/Установленная версия: 2\.47\.1/)).toBeInTheDocument();
    expect(screen.queryByText("Installing Git.Git...\nDone\n")).not.toBeInTheDocument();
    expect(logSpy).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Открыть лог" }));

    await waitFor(() => expect(logSpy).toHaveBeenCalledWith("job-done", 32768));
    expect(await screen.findByText(/Installing Git\.Git\.\.\./)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Скрыть лог" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Скрыть лог" }));
    await waitFor(() =>
      expect(screen.queryByText(/Installing Git\.Git\.\.\./)).not.toBeInTheDocument(),
    );
  });
});
