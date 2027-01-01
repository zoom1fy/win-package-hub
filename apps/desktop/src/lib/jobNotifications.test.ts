import { beforeEach, describe, expect, it } from "vitest";
import { fakeRef, makeBatch, makeJob } from "../test/fixtures";
import { setLocale } from "./i18n";
import { batchCompletionToast, jobCompletionToast } from "./jobNotifications";

const TITLE = "Install Git.Git";

beforeEach(() => {
  setLocale("ru");
});

describe("jobCompletionToast", () => {
  it("reports succeeded install/uninstall/upgrade jobs with action-specific titles", () => {
    const install = makeJob({
      id: "job-1",
      action: "install",
      title: TITLE,
      target: fakeRef("Git.Git"),
      state: "succeeded",
      revision: 3,
    });
    expect(jobCompletionToast(makeJob({ id: "job-1", state: "running", revision: 2 }), install)).toEqual({
      kind: "success",
      title: "Установлено",
      description: "Git.Git",
    });

    const uninstall = makeJob({
      id: "job-2",
      action: "uninstall",
      title: "Uninstall 7zip",
      target: fakeRef("7zip.7zip"),
      state: "succeeded",
    });
    expect(jobCompletionToast(null, uninstall)).toEqual({
      kind: "success",
      title: "Удалено",
      description: "7zip.7zip",
    });

    const upgrade = makeJob({
      id: "job-3",
      action: "upgrade",
      title: "Upgrade Git.Git",
      target: fakeRef("Git.Git"),
      state: "succeeded",
    });
    expect(jobCompletionToast(null, upgrade)).toEqual({
      kind: "success",
      title: "Обновлено",
      description: "Git.Git",
    });

    // Without a target the short subject is the tail of the English persisted title.
    const noTarget = makeJob({
      id: "job-3b",
      action: "uninstall",
      title: "Uninstall 7zip",
      target: null,
      state: "succeeded",
    });
    expect(jobCompletionToast(null, noTarget)).toEqual({
      kind: "success",
      title: "Удалено",
      description: "7zip",
    });

    const other = makeJob({
      id: "job-4",
      action: "refresh_sources",
      title: "Refresh sources",
      target: null,
      state: "succeeded",
    });
    expect(jobCompletionToast(null, other)).toEqual({
      kind: "success",
      title: "Готово: Обновление источников",
    });
  });

  it("mentions a required reboot in the succeeded toast", () => {
    const job = makeJob({
      id: "job-reboot",
      action: "install",
      title: TITLE,
      target: fakeRef("Git.Git"),
      state: "succeeded",
      outcome: { installed_version: "1.0.0", reboot_required: true, already_satisfied: false },
    });
    expect(jobCompletionToast(null, job)).toEqual({
      kind: "success",
      title: "Установлено",
      description: "Git.Git · Требуется перезагрузка",
    });
  });

  it("maps failed jobs to an error toast with the mapped title and hint (no raw code)", () => {
    const job = makeJob({
      id: "job-failed",
      action: "install",
      title: TITLE,
      target: fakeRef("Git.Git"),
      state: "failed",
      error: { code: "download_failed", message: "HTTP 503", retryable: true },
    });
    const toast = jobCompletionToast(makeJob({ id: "job-failed", state: "running" }), job);
    expect(toast).not.toBeNull();
    expect(toast).toMatchObject({
      kind: "error",
      title: "Не удалось выполнить: Установка Git.Git",
    });
    expect(toast?.description).toContain("Не удалось загрузить установщик");
    expect(toast?.description).toContain("Проверьте подключение к сети");
    expect(toast?.description).not.toContain("download_failed");
  });

  it("still shows an error toast for a failed job without error details", () => {
    const job = makeJob({
      id: "job-failed-bare",
      action: "uninstall",
      title: "Uninstall 7zip",
      target: fakeRef("7zip.7zip"),
      state: "failed",
      error: null,
    });
    expect(jobCompletionToast(null, job)).toEqual({
      kind: "error",
      title: "Не удалось выполнить: Удаление 7zip.7zip",
    });
  });

  it("reports cancelled jobs with an info toast and Russian title", () => {
    const job = makeJob({
      id: "job-cancelled",
      action: "upgrade",
      title: "Upgrade Git.Git",
      target: fakeRef("Git.Git"),
      state: "cancelled",
    });
    expect(jobCompletionToast(makeJob({ id: "job-cancelled", state: "cancelling" }), job)).toEqual({
      kind: "info",
      title: "Операция отменена: Обновление Git.Git",
    });
  });

  it("suppresses toasts for interrupted jobs (app exit/restart and helper_lost)", () => {
    const appExit = makeJob({
      id: "job-exit",
      state: { interrupted: { reason: "app_exit" } },
      error: { code: "interrupted.app_exit", message: "app exited", retryable: false },
    });
    const appRestart = makeJob({
      id: "job-restart",
      state: { interrupted: { reason: "app_restart" } },
      error: { code: "interrupted.app_restart", message: "app restarted", retryable: false },
    });
    const helperLost = makeJob({
      id: "job-lost",
      state: { interrupted: { reason: "helper_lost" } },
      error: { code: "interrupted.helper_lost", message: "pipe closed", retryable: false },
    });
    const failedHelperLost = makeJob({
      id: "job-lost-failed",
      state: "failed",
      error: { code: "interrupted.helper_lost", message: "pipe closed", retryable: false },
    });
    expect(jobCompletionToast(null, appExit)).toBeNull();
    expect(jobCompletionToast(null, appRestart)).toBeNull();
    expect(jobCompletionToast(null, helperLost)).toBeNull();
    expect(jobCompletionToast(null, failedHelperLost)).toBeNull();
  });

  it("ignores non-terminal jobs, already-terminal jobs and batch members", () => {
    const running = makeJob({ id: "job-run", state: "running" });
    expect(jobCompletionToast(null, running)).toBeNull();
    expect(jobCompletionToast(running, { ...running, revision: 2 })).toBeNull();

    const succeeded = makeJob({ id: "job-done", state: "succeeded", revision: 3 });
    expect(jobCompletionToast(succeeded, succeeded)).toBeNull();

    const batchJob = makeJob({ id: "job-batch", batch_id: "batch-1", state: "succeeded" });
    expect(jobCompletionToast(null, batchJob)).toBeNull();
  });
});

describe("batchCompletionToast", () => {
  it("reports a completed batch with succeeded/total", () => {
    const batch = makeBatch({
      id: "batch-ok",
      state: "completed",
      total: 3,
      done: 3,
      succeeded: 3,
      revision: 4,
    });
    expect(batchCompletionToast(makeBatch({ id: "batch-ok", state: "running" }), batch)).toEqual({
      kind: "success",
      title: "Обновление завершено",
      description: "Обновлено 3 из 3",
    });
  });

  it("reports completed_with_errors with succeeded/failed (and cancelled when present)", () => {
    const batch = makeBatch({
      id: "batch-errors",
      state: "completed_with_errors",
      total: 4,
      done: 4,
      succeeded: 2,
      failed: 1,
      cancelled: 1,
    });
    expect(batchCompletionToast(null, batch)).toEqual({
      kind: "error",
      title: "Обновление завершено с ошибками",
      description: "Успешно: 2 · Ошибок: 1 · Отменено: 1",
    });

    const withoutCancelled = makeBatch({
      id: "batch-errors-2",
      state: "completed_with_errors",
      total: 2,
      done: 2,
      succeeded: 1,
      failed: 1,
      cancelled: 0,
    });
    expect(batchCompletionToast(null, withoutCancelled)).toEqual({
      kind: "error",
      title: "Обновление завершено с ошибками",
      description: "Успешно: 1 · Ошибок: 1",
    });
  });

  it("reports a cancelled batch with done/total", () => {
    const batch = makeBatch({
      id: "batch-cancel",
      state: "cancelled",
      total: 5,
      done: 2,
      succeeded: 1,
      cancelled: 1,
    });
    expect(batchCompletionToast(makeBatch({ id: "batch-cancel", state: "running" }), batch)).toEqual({
      kind: "info",
      title: "Обновление отменено",
      description: "Выполнено 2 из 5",
    });
  });

  it("ignores non-terminal batches and suppresses repeated terminal snapshots", () => {
    const running = makeBatch({ id: "batch-run", state: "running" });
    expect(batchCompletionToast(null, running)).toBeNull();
    expect(batchCompletionToast(null, makeBatch({ id: "batch-q", state: "queued" }))).toBeNull();

    const completed = makeBatch({ id: "batch-done", state: "completed", total: 1, done: 1, succeeded: 1 });
    expect(batchCompletionToast(completed, { ...completed, revision: 5 })).toBeNull();
    expect(
      batchCompletionToast(
        makeBatch({ id: "batch-done", state: "cancelled" }),
        { ...completed, revision: 6 },
      ),
    ).toBeNull();
  });
});
