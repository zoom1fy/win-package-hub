import { useState, type FormEvent } from "react";
import type {
  InstallModeDto,
  InstallScopeDto,
  SettingsDto,
  ThemeDto,
} from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { Field } from "../../components/Field";
import { PageHeader } from "../../components/PageHeader";
import { Select, type SelectOption } from "../../components/Select";
import { Switch } from "../../components/Switch";
import { toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useUpdateSettingsMutation } from "../../lib/mutations";
import { useSessionStore } from "../../stores/session";

const APP_VERSION = "0.1.0";

function settingsEqual(a: SettingsDto | null, b: SettingsDto | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * Settings: explicit save of the full `SettingsDto` (hidden history/advanced fields
 * are carried over from the current snapshot untouched), unsaved-changes indicator.
 */
export function SettingsPage() {
  const t = useT();
  const settings = useSessionStore((state) => state.settings);
  const mutation = useUpdateSettingsMutation();
  const [draftState, setDraftState] = useState<SettingsDto | null>(null);
  const dirty = draftState != null && !settingsEqual(draftState, settings);
  const draft = dirty ? draftState : settings;
  const saving = mutation.isPending;
  const updateInstall = (patch: Partial<SettingsDto["install"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, install: { ...draft.install, ...patch } });
  };
  const updateUi = (patch: Partial<SettingsDto["ui"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, ui: { ...draft.ui, ...patch } });
  };
  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!draft || !dirty || saving) return;
    mutation.mutate(draft, {
      onSuccess: () => {
        setDraftState(null);
        toastSuccess(t("settings.saved"));
      },
      onError: (error) => toastError(error, t("settings.saveError")),
    });
  };
  const scopeOptions: SelectOption<InstallScopeDto>[] = [
    { value: "any", label: t("install.scope.any") },
    { value: "user", label: t("install.scope.user") },
    { value: "machine", label: t("install.scope.machine") },
  ];
  const modeOptions: SelectOption<InstallModeDto>[] = [
    { value: "default", label: t("install.mode.default") },
    { value: "silent", label: t("install.mode.silent") },
    { value: "interactive", label: t("install.mode.interactive") },
  ];
  const themeOptions: SelectOption<ThemeDto>[] = [
    { value: "system", label: t("settings.ui.theme.system") },
    { value: "light", label: t("settings.ui.theme.light") },
    { value: "dark", label: t("settings.ui.theme.dark") },
  ];
  return (
    <div className="page settings-page">
      <PageHeader
        title={t("settings.title")}
        subtitle={t("settings.subtitle")}
        actions={dirty ? <Badge tone="warning" size="md" icon="info">{t("settings.unsaved")}</Badge> : null}
      />
      {!draft ? (
        <div className="card">
          <EmptyState icon="sliders" title={t("settings.noSettings")} />
        </div>
      ) : (
        <form className="settings-form" onSubmit={onSubmit} noValidate>
          <section className="card settings-card" aria-labelledby="settings-install-title">
            <h2 className="settings-card__title" id="settings-install-title">
              {t("settings.section.install")}
            </h2>
            <div className="settings-grid">
              <Field label={t("settings.install.defaultScope")} htmlFor="settings-default-scope">
                <Select
                  id="settings-default-scope"
                  value={draft.install.default_scope}
                  onValueChange={(value) => updateInstall({ default_scope: value })}
                  options={scopeOptions}
                  disabled={saving}
                />
              </Field>
              <Field label={t("settings.install.defaultMode")} htmlFor="settings-default-mode">
                <Select
                  id="settings-default-mode"
                  value={draft.install.default_mode}
                  onValueChange={(value) => updateInstall({ default_mode: value })}
                  options={modeOptions}
                  disabled={saving}
                />
              </Field>
            </div>
            <div className="settings-switches">
              <Switch
                checked={draft.install.accept_package_agreements}
                onCheckedChange={(checked) => updateInstall({ accept_package_agreements: checked })}
                label={t("settings.install.acceptPackageAgreements")}
                description={t("settings.install.acceptPackageAgreementsHint")}
                disabled={saving}
              />
              <Switch
                checked={draft.install.accept_source_agreements}
                onCheckedChange={(checked) => updateInstall({ accept_source_agreements: checked })}
                label={t("settings.install.acceptSourceAgreements")}
                description={t("settings.install.acceptSourceAgreementsHint")}
                disabled={saving}
              />
              <Switch
                checked={draft.install.skip_dependencies}
                onCheckedChange={(checked) => updateInstall({ skip_dependencies: checked })}
                label={t("settings.install.skipDependencies")}
                description={t("settings.install.skipDependenciesHint")}
                disabled={saving}
              />
            </div>
          </section>
          <section className="card settings-card" aria-labelledby="settings-ui-title">
            <h2 className="settings-card__title" id="settings-ui-title">
              {t("settings.section.ui")}
            </h2>
            <div className="settings-grid">
              <Field label={t("settings.ui.theme")} htmlFor="settings-theme">
                <Select
                  id="settings-theme"
                  value={draft.ui.theme}
                  onValueChange={(value) => updateUi({ theme: value })}
                  options={themeOptions}
                  disabled={saving}
                />
              </Field>
            </div>
            <div className="settings-switches">
              <Switch
                checked={draft.ui.close_to_tray}
                onCheckedChange={(checked) => updateUi({ close_to_tray: checked })}
                label={t("settings.ui.closeToTray")}
                description={t("settings.ui.closeToTrayHint")}
                disabled={saving}
              />
              <Switch
                checked={draft.ui.notifications}
                onCheckedChange={(checked) => updateUi({ notifications: checked })}
                label={t("settings.ui.notifications")}
                description={t("settings.ui.notificationsHint")}
                disabled={saving}
              />
            </div>
          </section>
          <section className="card settings-card settings-about" aria-labelledby="settings-about-title">
            <h2 className="settings-card__title" id="settings-about-title">
              {t("settings.section.about")}
            </h2>
            <div className="settings-about__row">
              <span className="settings-about__name">{t("app.name")}</span>
              <span className="settings-about__version">
                {t("settings.about.version", { version: APP_VERSION })}
              </span>
            </div>
          </section>
          <div className="settings-footer">
            <span className="settings-footer__status" aria-live="polite">
              {dirty ? t("settings.unsaved") : ""}
            </span>
            <div className="settings-footer__actions">
              <Button
                variant="secondary"
                icon="rotate-ccw"
                disabled={!dirty || saving}
                onClick={() => setDraftState(null)}
              >
                {t("settings.reset")}
              </Button>
              <Button
                type="submit"
                variant="primary"
                icon="check"
                loading={saving}
                disabled={!dirty}
              >
                {saving ? t("settings.saving") : t("settings.save")}
              </Button>
            </div>
          </div>
        </form>
      )}
    </div>
  );
}
