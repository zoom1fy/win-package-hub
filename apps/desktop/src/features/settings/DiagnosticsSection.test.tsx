import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DiagnosticsDto } from "../../bindings";
import { api } from "../../lib/ipc";
import { useUiStore } from "../../stores/ui";
import { makeProvider, makeSettings } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { DiagnosticsSection } from "./DiagnosticsSection";

const diagnostics: DiagnosticsDto = {
  generated_at: "2026-12-31T10:00:00.000Z",
  app_version: "0.1.0",
  os: "Windows 11 (build 10.0.26100)",
  runtime_mode: "winget",
  data_dir: "C:\\Users\\test\\AppData\\Local\\com.winpackagehub.desktop",
  log_dir: "C:\\Users\\test\\AppData\\Local\\com.winpackagehub.desktop\\logs",
  job_log_dir: "C:\\Users\\test\\AppData\\Local\\com.winpackagehub.desktop\\logs\\jobs",
  log_files: ["C:\\Users\\test\\AppData\\Local\\com.winpackagehub.desktop\\logs\\win-package-hub.log.2026-12-31"],
  db_schema_version: 1,
  settings: makeSettings(),
  providers: [makeProvider()],
  helper_state: { state: "inactive" },
  settings_load_warning: "settings.json was corrupt",
  active_jobs: 2,
  recent_failures: [
    {
      id: "job-1",
      action: "install",
      provider: "winget",
      target: { provider: "winget", id: "Git.Git", source: null },
      state: "failed",
      error_code: "installer_failed",
      error_message: "msi failed",
      created_at: "2026-12-31T09:00:00Z",
      finished_at: "2026-12-31T09:01:00Z",
    },
  ],
  warnings: ["history (failed): storage busy"],
  app_log_tail: "info win-package-hub runtime initialized",
  text: "win-package-hub diagnostics\napp_version: 0.1.0\n",
};

afterEach(() => {
  vi.restoreAllMocks();
  Reflect.deleteProperty(navigator, "clipboard");
});

describe("DiagnosticsSection", () => {
  it("renders diagnostics data, warnings and settings load warning", async () => {
    vi.spyOn(api, "getDiagnostics").mockResolvedValue(diagnostics);
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    expect(await screen.findByText("0.1.0")).toBeInTheDocument();
    expect(screen.getByText("Windows 11 (build 10.0.26100)")).toBeInTheDocument();
    expect(screen.getAllByText(/winget/).length).toBeGreaterThan(0);
    expect(screen.getByText(diagnostics.data_dir)).toBeInTheDocument();
    expect(screen.getByText(diagnostics.log_dir)).toBeInTheDocument();
    expect(screen.getByText(/settings.json was corrupt/)).toBeInTheDocument();
    expect(screen.getByText(/history \(failed\): storage busy/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Скопировать диагностику" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Экспортировать в файл…" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Открыть папку логов" })).toBeEnabled();
  });

  it("fetches fresh diagnostics and copies the report text to the clipboard", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    const getSpy = vi.spyOn(api, "getDiagnostics").mockResolvedValue(diagnostics);
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    await screen.findByText("0.1.0");
    await user.click(screen.getByRole("button", { name: "Скопировать диагностику" }));

    await waitFor(() => expect(writeText).toHaveBeenCalledWith(diagnostics.text));
    expect(getSpy).toHaveBeenCalledTimes(2);
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "success",
        title: "Диагностика скопирована в буфер обмена",
      }),
    );
  });

  it("exports diagnostics through the backend command and shows the saved path", async () => {
    vi.spyOn(api, "getDiagnostics").mockResolvedValue(diagnostics);
    const exportSpy = vi.spyOn(api, "exportDiagnostics").mockResolvedValue({
      saved: true,
      path: "C:\\Users\\test\\Desktop\\win-package-hub-diagnostics.txt",
      bytes: diagnostics.text.length,
    });
    const user = userEvent.setup();
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    await screen.findByText("0.1.0");
    await user.click(screen.getByRole("button", { name: "Экспортировать в файл…" }));

    await waitFor(() => expect(exportSpy).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "success",
        title: "Диагностика сохранена",
        description: "C:\\Users\\test\\Desktop\\win-package-hub-diagnostics.txt",
      }),
    );
  });

  it("reports a cancelled export dialog quietly with an info toast", async () => {
    vi.spyOn(api, "getDiagnostics").mockResolvedValue(diagnostics);
    vi.spyOn(api, "exportDiagnostics").mockResolvedValue({
      saved: false,
      path: null,
      bytes: 0,
    });
    const user = userEvent.setup();
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    await screen.findByText("0.1.0");
    await user.click(screen.getByRole("button", { name: "Экспортировать в файл…" }));

    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "info",
        title: "Экспорт диагностики отменён",
      }),
    );
  });

  it("opens the logs folder through the backend command", async () => {
    vi.spyOn(api, "getDiagnostics").mockResolvedValue(diagnostics);
    const openSpy = vi.spyOn(api, "openLogsFolder").mockResolvedValue(null);
    const user = userEvent.setup();
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    await screen.findByText("0.1.0");
    await user.click(screen.getByRole("button", { name: "Открыть папку логов" }));
    await waitFor(() => expect(openSpy).toHaveBeenCalledTimes(1));
  });

  it("shows an error state with a retry action when diagnostics cannot be loaded", async () => {
    vi.spyOn(api, "getDiagnostics")
      .mockRejectedValueOnce(new Error("storage unavailable"))
      .mockResolvedValueOnce(diagnostics);
    const user = userEvent.setup();
    renderWithProviders(<DiagnosticsSection />, { withRouter: false });

    expect(await screen.findByRole("alert")).toHaveTextContent("storage unavailable");
    await user.click(screen.getByRole("button", { name: "Повторить" }));
    expect(await screen.findByText("0.1.0")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
