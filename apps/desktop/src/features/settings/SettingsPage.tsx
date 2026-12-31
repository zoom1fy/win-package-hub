import { useMemo, useState, type FormEvent } from "react";
import type {
  InstallModeDto,
  InstallScopeDto,
  LanguageDto,
  LogLevelDto,
  SettingsDto,
  ThemeDto,
} from "../../bindings";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { Field } from "../../components/Field";
import { TextInput } from "../../components/Input";
import { PageHeader } from "../../components/PageHeader";
import { Select, type SelectOption } from "../../components/Select";
import { Switch } from "../../components/Switch";
import { toastError, toastSuccess } from "../../lib/feedback";
import { useT } from "../../lib/i18n";
import { useUpdateSettingsMutation } from "../../lib/mutations";
import { useSessionStore } from "../../stores/session";
import { DiagnosticsSection } from "./DiagnosticsSection";
import { HISTORY_LIMITS, validateSettingsDraft } from "./settingsValidation";

function settingsEqual(a: SettingsDto | null, b: SettingsDto | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function NumberField({
  id,
  label,
  hint,
  value,
  min,
  max,
  error,
  disabled,
  onChange,
}: {
  id: string;
  label: string;
  hint: string;
  value: number;
  min: number;
  max: number;
  error: string | null;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  return (
    <Field label={label} htmlFor={id} hint={hint} error={error}>
      <TextInput
        id={id}
        type="number"
        inputMode="numeric"
        min={min}
        max={max}
        step={1}
        value={Number.isFinite(value) ? value : ""}
        invalid={error != null}
        disabled={disabled}
        className="input--number"
        onChange={(event) => {
          const raw = event.target.value;
          onChange(raw === "" ? 0 : Math.trunc(Number(raw)));
        }}
      />
    </Field>
  );
}

/** Settings: explicit save of the full `SettingsDto`, unsaved-changes indicator. */
export function SettingsPage() {
  const t = useT();
  const settings = useSessionStore((state) => state.settings);
  const mutation = useUpdateSettingsMutation();
  const [draftState, setDraftState] = useState<SettingsDto | null>(null);

  const dirty = draftState != null && !settingsEqual(draftState, settings);
  const draft = dirty ? draftState : settings;
  const validation = useMemo(
    () =>
      draft
        ? validateSettingsDraft(draft, t)
        : { retentionDays: null, logRetentionDays: null, maxEntries: null, valid: false },
    [draft, t],
  );

  const saving = mutation.isPending;

  const updateInstall = (patch: Partial<SettingsDto["install"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, install: { ...draft.install, ...patch } });
  };
  const updateUi = (patch: Partial<SettingsDto["ui"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, ui: { ...draft.ui, ...patch } });
  };
  const updateHistory = (patch: Partial<SettingsDto["history"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, history: { ...draft.history, ...patch } });
  };
  const updateAdvanced = (patch: Partial<SettingsDto["advanced"]>) => {
    if (!draft) return;
    setDraftState({ ...draft, advanced: { ...draft.advanced, ...patch } });
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!draft || !dirty || !validation.valid || saving) return;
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
  const languageOptions: SelectOption<LanguageDto>[] = [
    { value: "ru", label: t("settings.ui.language.ru") },
    { value: "en", label: t("settings.ui.language.en") },
  ];
  const logLevelOptions: SelectOption<LogLevelDto>[] = [
    { value: "error", label: t("settings.logLevel.error") },
    { value: "warn", label: t("settings.logLevel.warn") },
    { value: "info", label: t("settings.logLevel.info") },
    { value: "debug", label: t("settings.logLevel.debug") },
    { value: "trace", label: t("settings.logLevel.trace") },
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
                checked={draft.install.auto_refresh_sources}
                onCheckedChange={(checked) => updateInstall({ auto_refresh_sources: checked })}
                label={t("settings.install.autoRefreshSources")}
                description={t("settings.install.autoRefreshSourcesHint")}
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
              <Field
                label={t("settings.ui.language")}
                htmlFor="settings-language"
                hint={t("settings.ui.languageHint")}
              >
                <Select
                  id="settings-language"
                  value={draft.ui.language}
                  onValueChange={(value) => updateUi({ language: value })}
                  options={languageOptions}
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

          <section className="card settings-card" aria-labelledby="settings-history-title">
            <h2 className="settings-card__title" id="settings-history-title">
              {t("settings.section.history")}
            </h2>
            <div className="settings-grid settings-grid--three">
              <NumberField
                id="settings-retention-days"
                label={t("settings.history.retentionDays")}
                hint={t("settings.history.retentionDaysHint")}
                value={draft.history.retention_days}
                min={HISTORY_LIMITS.retentionDays.min}
                max={HISTORY_LIMITS.retentionDays.max}
                error={validation.retentionDays}
                disabled={saving}
                onChange={(value) => updateHistory({ retention_days: value })}
              />
              <NumberField
                id="settings-log-retention-days"
                label={t("settings.history.logRetentionDays")}
                hint={t("settings.history.logRetentionDaysHint")}
                value={draft.history.log_retention_days}
                min={HISTORY_LIMITS.logRetentionDays.min}
                max={HISTORY_LIMITS.logRetentionDays.max}
                error={validation.logRetentionDays}
                disabled={saving}
                onChange={(value) => updateHistory({ log_retention_days: value })}
              />
              <NumberField
                id="settings-max-entries"
                label={t("settings.history.maxEntries")}
                hint={t("settings.history.maxEntriesHint")}
                value={draft.history.max_entries}
                min={HISTORY_LIMITS.maxEntries.min}
                max={HISTORY_LIMITS.maxEntries.max}
                error={validation.maxEntries}
                disabled={saving}
                onChange={(value) => updateHistory({ max_entries: value })}
              />
            </div>
          </section>

          <section className="card settings-card" aria-labelledby="settings-advanced-title">
            <h2 className="settings-card__title" id="settings-advanced-title">
              {t("settings.section.advanced")}
            </h2>
            <div className="settings-grid">
              <Field
                label={t("settings.advanced.logLevel")}
                htmlFor="settings-log-level"
                hint={t("settings.advanced.logLevelHint")}
              >
                <Select
                  id="settings-log-level"
                  value={draft.advanced.log_level}
                  onValueChange={(value) => updateAdvanced({ log_level: value })}
                  options={logLevelOptions}
                  disabled={saving}
                />
              </Field>
            </div>
          </section>

          <DiagnosticsSection />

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
                disabled={!dirty || !validation.valid}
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
