import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useJobsStore } from "../../stores/jobs";
import { useUiStore } from "../../stores/ui";
import {
  makeDetails,
  makeJob,
  makeSettings,
  makeSubmitResult,
  makeSummary,
} from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { InstallDialog } from "./InstallDialog";

describe("InstallDialog", () => {
  it("submits an exact SubmitRequestDto built from the form state", async () => {
    const user = userEvent.setup();
    const pkg = makeSummary();
    const details = makeDetails();
    const settings = makeSettings();
    const onClose = vi.fn();
    const createdJob = makeJob({ id: "job-install-1", action: "install", title: "Install Git.Git" });
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: createdJob }));

    renderWithProviders(
      <InstallDialog pkg={pkg} details={details} settings={settings} onClose={onClose} />,
      { withRouter: false },
    );

    expect(screen.getByRole("dialog", { name: "Установка пакета" })).toBeInTheDocument();

    // Settings defaults: scope any, mode default, agreements unchecked, skip unchecked.
    expect(screen.getByLabelText("Версия")).toHaveValue("__latest__");
    expect(screen.getByLabelText("Область установки")).toHaveValue("any");
    expect(screen.getByLabelText("Режим установки")).toHaveValue("default");
    expect(screen.getByLabelText(/Принять условия/)).not.toBeChecked();
    expect(screen.getByLabelText(/Не устанавливать зависимости/)).not.toBeChecked();

    await user.selectOptions(screen.getByLabelText("Версия"), "2.47.0");
    await user.selectOptions(screen.getByLabelText("Область установки"), "machine");
    await user.selectOptions(screen.getByLabelText("Режим установки"), "silent");
    await user.type(screen.getByLabelText(/Папка установки/), "D:\\Apps\\Git");
    await user.click(screen.getByLabelText(/Принять условия/));
    await user.click(screen.getByLabelText(/Не устанавливать зависимости/));
    await user.click(screen.getByRole("button", { name: "Установить" }));

    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith({
      action: "install",
      package: { provider: "fake", id: "Git.Git", source: null },
      version: "2.47.0",
      scope: "machine",
      mode: "silent",
      install_location: "D:\\Apps\\Git",
      accept_package_agreements: true,
      skip_dependencies: true,
    });

    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    // The returned job is recorded in the jobs store immediately.
    expect(useJobsStore.getState().jobsById["job-install-1"]).toEqual(createdJob);
    expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
      kind: "success",
      title: "Задача установки добавлена в очередь",
    });
  });

  it("uses settings defaults and the latest version (null) when nothing is changed", async () => {
    const user = userEvent.setup();
    const pkg = makeSummary();
    const details = makeDetails();
    const settings = makeSettings({
      install: {
        default_scope: "user",
        default_mode: "silent",
        accept_package_agreements: true,
        accept_source_agreements: false,
        auto_refresh_sources: false,
        skip_dependencies: true,
      },
    });
    const onClose = vi.fn();
    const submitSpy = vi
      .spyOn(api, "submitJob")
      .mockResolvedValue(makeSubmitResult({ job: makeJob({ id: "job-install-2" }) }));

    renderWithProviders(
      <InstallDialog pkg={pkg} details={details} settings={settings} onClose={onClose} />,
      { withRouter: false },
    );

    expect(screen.getByLabelText("Область установки")).toHaveValue("user");
    expect(screen.getByLabelText("Режим установки")).toHaveValue("silent");
    expect(screen.getByLabelText(/Принять условия/)).toBeChecked();
    expect(screen.getByLabelText(/Не устанавливать зависимости/)).toBeChecked();

    await user.click(screen.getByRole("button", { name: "Установить" }));

    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(submitSpy).toHaveBeenCalledWith({
      action: "install",
      package: pkg.package,
      version: null,
      scope: "user",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
    await waitFor(() => expect(onClose).toHaveBeenCalled());
  });

  it("keeps the dialog open and shows an error toast when submitJob fails", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    vi.spyOn(api, "submitJob").mockRejectedValue({
      code: "conflict",
      message: "already running",
      retryable: true,
    });

    renderWithProviders(
      <InstallDialog pkg={makeSummary()} details={makeDetails()} settings={makeSettings()} onClose={onClose} />,
      { withRouter: false },
    );

    await user.click(screen.getByRole("button", { name: "Установить" }));

    await waitFor(() => expect(useUiStore.getState().toasts).toHaveLength(1));
    expect(useUiStore.getState().toasts[0]).toMatchObject({
      kind: "error",
      title: "Не удалось запустить установку",
    });
    expect(useUiStore.getState().toasts[0]?.description).toContain("Конфликт с другой операцией");
    expect(useUiStore.getState().toasts[0]?.description).toMatch(/Дождитесь завершения активной операции/);
    expect(useUiStore.getState().toasts[0]?.description).not.toContain("conflict");
    expect(onClose).not.toHaveBeenCalled();
  });
});
