import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/ipc";
import { useSessionStore } from "../../stores/session";
import { useUiStore } from "../../stores/ui";
import { makeSettings, makeSnapshot } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { SettingsPage } from "./SettingsPage";

const initialSettings = makeSettings();

beforeEach(() => {
  useSessionStore.getState().hydrateFromSnapshot(makeSnapshot({ settings: initialSettings }));
});

describe("SettingsPage", () => {
  it("saves the full settings document with the edited fields and applies the theme", async () => {
    const user = userEvent.setup();
    const updateSpy = vi
      .spyOn(api, "updateSettings")
      .mockImplementation(async (settings) => settings);

    renderWithProviders(<SettingsPage />, { withRouter: false });

    const saveButton = screen.getByRole("button", { name: "Сохранить изменения" });
    expect(saveButton).toBeDisabled();
    expect(screen.queryByText("Есть несохранённые изменения")).not.toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("Тема"), "dark");
    await user.click(screen.getByLabelText(/Принимать условия пакетов/));

    expect(screen.getAllByText("Есть несохранённые изменения").length).toBeGreaterThan(0);
    expect(saveButton).toBeEnabled();

    await user.click(saveButton);

    await waitFor(() => expect(updateSpy).toHaveBeenCalledTimes(1));
    expect(updateSpy).toHaveBeenCalledWith({
      ...initialSettings,
      install: { ...initialSettings.install, accept_package_agreements: true },
      ui: { ...initialSettings.ui, theme: "dark" },
    });

    await waitFor(() =>
      expect(useSessionStore.getState().settings?.ui.theme).toBe("dark"),
    );
    expect(useSessionStore.getState().settings?.install.accept_package_agreements).toBe(true);
    expect(document.documentElement.dataset.theme).toBe("dark");
    await waitFor(() =>
      expect(useUiStore.getState().toasts.at(-1)).toMatchObject({
        kind: "success",
        title: "Настройки сохранены",
      }),
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Сохранить изменения" })).toBeDisabled(),
    );
  });

  it("hides diagnostics, history/log retention and log-level sections and shows About", () => {
    renderWithProviders(<SettingsPage />, { withRouter: false });

    expect(screen.getByText("Установка по умолчанию")).toBeInTheDocument();
    expect(screen.getByText("Интерфейс")).toBeInTheDocument();
    expect(screen.getByText("О программе")).toBeInTheDocument();
    expect(screen.getByText("win-package-hub")).toBeInTheDocument();
    expect(screen.getByText("Версия 0.1.0")).toBeInTheDocument();

    expect(screen.queryByText("Диагностика")).not.toBeInTheDocument();
    expect(screen.queryByText("История и логи")).not.toBeInTheDocument();
    expect(screen.queryByText("Дополнительно")).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/Хранить историю/)).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Максимум записей истории")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Уровень логирования")).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/Автоматически обновлять источники/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /диагностик/i })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /папку логов/i })).not.toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/WPH_|runtime|PID|схема|логов/i);
  });

  it("keeps hidden history, advanced and auto-refresh fields untouched when saving", async () => {
    const user = userEvent.setup();
    const updateSpy = vi
      .spyOn(api, "updateSettings")
      .mockImplementation(async (settings) => settings);
    renderWithProviders(<SettingsPage />, { withRouter: false });
    await user.selectOptions(screen.getByLabelText("Тема"), "light");
    const saveButton = screen.getByRole("button", { name: "Сохранить изменения" });
    expect(saveButton).toBeEnabled();
    await user.click(saveButton);
    await waitFor(() => expect(updateSpy).toHaveBeenCalledTimes(1));
    const saved = updateSpy.mock.calls[0]?.[0];
    expect(saved).toEqual({
      ...initialSettings,
      ui: { ...initialSettings.ui, theme: "light" },
    });
    expect(saved?.history).toEqual(initialSettings.history);
    expect(saved?.advanced).toEqual(initialSettings.advanced);
    expect(saved?.install.auto_refresh_sources).toBe(initialSettings.install.auto_refresh_sources);
    expect(saved?.schema_version).toBe(1);
  });

  it("reverts unsaved edits with 'Отменить изменения'", async () => {
    const user = userEvent.setup();
    renderWithProviders(<SettingsPage />, { withRouter: false });

    const themeSelect = screen.getByLabelText("Тема");
    expect(themeSelect).toHaveValue("system");
    await user.selectOptions(themeSelect, "light");
    expect(themeSelect).toHaveValue("light");

    await user.click(screen.getByRole("button", { name: "Отменить изменения" }));
    expect(screen.getByLabelText("Тема")).toHaveValue("system");
    expect(screen.queryByText("Есть несохранённые изменения")).not.toBeInTheDocument();
  });
});
