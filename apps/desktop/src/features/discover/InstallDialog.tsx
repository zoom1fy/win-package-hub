import { useId, useState } from "react";
import type {
  InstallModeDto,
  InstallScopeDto,
  PackageDetailsDto,
  PackageSummaryDto,
  SettingsDto,
} from "../../bindings";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { Field } from "../../components/Field";
import { TextInput } from "../../components/Input";
import { Modal } from "../../components/Modal";
import { Select, type SelectOption } from "../../components/Select";
import { toastError, toastSuccess } from "../../lib/feedback";
import { sortVersionsNewestFirst } from "../../lib/format";
import { useT } from "../../lib/i18n";
import { formatJobTitle } from "../../lib/jobTitle";
import { useSubmitJobMutation } from "../../lib/mutations";
import { buildInstallRequest } from "../../lib/requests";

const LATEST = "__latest__";

export interface InstallDialogProps {
  pkg: PackageSummaryDto;
  details: PackageDetailsDto | null;
  settings: SettingsDto | null;
  onClose: () => void;
}

/**
 * Install dialog: version / scope / mode / location plus agreement and dependency
 * checkboxes. Defaults come from `settings.install`; submit builds an exact
 * `SubmitRequestDto` (`action: "install"`).
 */
export function InstallDialog({ pkg, details, settings, onClose }: InstallDialogProps) {
  const t = useT();
  const idPrefix = useId();
  const formId = `${idPrefix}-form`;
  const mutation = useSubmitJobMutation();

  const [version, setVersion] = useState<string>(LATEST);
  const [scope, setScope] = useState<InstallScopeDto>(settings?.install.default_scope ?? "any");
  const [mode, setMode] = useState<InstallModeDto>(settings?.install.default_mode ?? "default");
  const [location, setLocation] = useState("");
  const [acceptAgreements, setAcceptAgreements] = useState(
    settings?.install.accept_package_agreements ?? false,
  );
  const [skipDependencies, setSkipDependencies] = useState(
    settings?.install.skip_dependencies ?? false,
  );

  const latestLabel = details?.latest_version
    ? `${t("install.versionLatest")} (${details.latest_version})`
    : (pkg.latest_version
      ? `${t("install.versionLatest")} (${pkg.latest_version})`
      : t("install.versionLatest"));

  const versionOptions: SelectOption<string>[] = [
    { value: LATEST, label: latestLabel },
    // Newest first, matching the details pane; the native select handles 80+ options fine.
    ...sortVersionsNewestFirst(details?.versions ?? []).map((value) => ({ value, label: value })),
  ];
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

  const submit = () => {
    const request = buildInstallRequest({
      package: pkg.package,
      version: version === LATEST ? null : version,
      scope,
      mode,
      installLocation: location.trim() ? location.trim() : null,
      acceptPackageAgreements: acceptAgreements,
      skipDependencies,
    });
    mutation.mutate(request, {
      onSuccess: (result) => {
        toastSuccess(
          result.deduplicated ? t("install.dedup") : t("install.success"),
          formatJobTitle(result.job),
        );
        onClose();
      },
      onError: (error) => toastError(error, t("install.error")),
    });
  };

  return (
    <Modal
      open
      title={t("install.title")}
      onClose={onClose}
      busy={mutation.isPending}
      footer={
        <>
          <Button variant="secondary" onClick={onClose} disabled={mutation.isPending}>
            {t("action.cancelDialog")}
          </Button>
          <Button
            type="submit"
            form={formId}
            variant="primary"
            icon="download"
            loading={mutation.isPending}
          >
            {mutation.isPending ? t("install.submitting") : t("install.submit")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        className="form-stack"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <div className="modal-package">
          <span className="monogram monogram--md" aria-hidden="true">
            {pkg.name.trim().charAt(0).toUpperCase() || "?"}
          </span>
          <div className="modal-package__text">
            <div className="modal-package__name">{pkg.name}</div>
            <div className="modal-package__meta">
              {pkg.package.id}
              {pkg.publisher ? ` · ${pkg.publisher}` : ""}
            </div>
          </div>
        </div>

        <div className="form-grid">
          <Field label={t("install.version")} htmlFor={`${idPrefix}-version`}>
            <Select
              id={`${idPrefix}-version`}
              value={version}
              onValueChange={setVersion}
              options={versionOptions}
              disabled={mutation.isPending}
            />
          </Field>
          <Field label={t("install.scope")} htmlFor={`${idPrefix}-scope`}>
            <Select
              id={`${idPrefix}-scope`}
              value={scope}
              onValueChange={setScope}
              options={scopeOptions}
              disabled={mutation.isPending}
            />
          </Field>
          <Field label={t("install.mode")} htmlFor={`${idPrefix}-mode`}>
            <Select
              id={`${idPrefix}-mode`}
              value={mode}
              onValueChange={setMode}
              options={modeOptions}
              disabled={mutation.isPending}
            />
          </Field>
          <Field label={t("install.location")} htmlFor={`${idPrefix}-location`}>
            <TextInput
              id={`${idPrefix}-location`}
              value={location}
              onChange={(event) => setLocation(event.target.value)}
              placeholder={t("install.locationPlaceholder")}
              disabled={mutation.isPending}
              spellCheck={false}
              autoComplete="off"
            />
          </Field>
        </div>

        <div className="form-checks">
          <Checkbox
            checked={acceptAgreements}
            onCheckedChange={setAcceptAgreements}
            disabled={mutation.isPending}
            label={t("install.acceptAgreements")}
            description={t("install.acceptAgreementsHint")}
          />
          <Checkbox
            checked={skipDependencies}
            onCheckedChange={setSkipDependencies}
            disabled={mutation.isPending}
            label={t("install.skipDependencies")}
          />
        </div>
      </form>
    </Modal>
  );
}
