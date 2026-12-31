import { fireEvent, screen, waitFor } from "@testing-library/react";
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

  it("validates numeric ranges and does not submit invalid history settings", async () => {
    const user = userEvent.setup();
    const updateSpy = vi
      .spyOn(api, "updateSettings")
      .mockImplementation(async (settings) => settings);

    renderWithProviders(<SettingsPage />, { withRouter: false });

    const retentionInput = screen.getByLabelText("Хранить историю, дней");
    fireEvent.change(retentionInput, { target: { value: "0" } });

    expect(screen.getByText("Допустимое значение: от 1 до 3650")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Сохранить изменения" })).toBeDisabled();

    fireEvent.change(retentionInput, { target: { value: "30" } });
    expect(screen.queryByText("Допустимое значение: от 1 до 3650")).not.toBeInTheDocument();
    const saveButton = screen.getByRole("button", { name: "Сохранить изменения" });
    expect(saveButton).toBeEnabled();

    await user.click(saveButton);
    await waitFor(() => expect(updateSpy).toHaveBeenCalledTimes(1));
    expect(updateSpy.mock.calls[0]?.[0].history).toEqual({
      retention_days: 30,
      max_entries: 10_000,
      log_retention_days: 30,
    });
    expect(updateSpy.mock.calls[0]?.[0].schema_version).toBe(1);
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
