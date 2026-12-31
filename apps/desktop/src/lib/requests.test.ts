import { describe, expect, it } from "vitest";
import { fakeRef, makeInstalled, makeJob, makeSettings, makeUpgrade } from "../test/fixtures";
import {
  agreementsKind,
  buildAgreementsRetryRequest,
  buildElevatedRetryRequest,
  buildInstallRequest,
  buildUninstallRequest,
  buildUpgradeAllRequest,
  buildUpgradeRequest,
  canAgreementsRetry,
  canElevatedRetry,
  scopeInfoToRequestScope,
} from "./requests";

describe("submit request builders", () => {
  it("maps installed scope info to request scope", () => {
    expect(scopeInfoToRequestScope("user")).toBe("user");
    expect(scopeInfoToRequestScope("machine")).toBe("machine");
    expect(scopeInfoToRequestScope("unknown")).toBe("any");
  });

  it("builds an install request with explicit nulls", () => {
    const request = buildInstallRequest({
      package: { provider: "fake", id: "Git.Git", source: null },
      version: null,
      scope: "any",
      mode: "default",
      installLocation: null,
      acceptPackageAgreements: false,
      skipDependencies: false,
    });
    expect(request).toEqual({
      action: "install",
      package: { provider: "fake", id: "Git.Git", source: null },
      version: null,
      scope: "any",
      mode: "default",
      install_location: null,
      accept_package_agreements: false,
      skip_dependencies: false,
    });
  });

  it("builds an uninstall request using the installed scope and default mode", () => {
    expect(buildUninstallRequest(makeInstalled({ scope: "machine" }))).toEqual({
      action: "uninstall",
      package: { provider: "fake", id: "Git.Git", source: null },
      scope: "machine",
      mode: "default",
    });
    expect(buildUninstallRequest(makeInstalled({ scope: "unknown" })).scope).toBe("any");
  });

  it("builds a single upgrade request for the available version with safe defaults", () => {
    const request = buildUpgradeRequest(makeUpgrade({ scope: "user" }));
    expect(request).toEqual({
      action: "upgrade",
      package: { provider: "fake", id: "Git.Git", source: null },
      version: "2.47.1",
      scope: "user",
      mode: "default",
      accept_package_agreements: false,
      skip_dependencies: false,
    });
  });

  it("uses install defaults from settings for a single upgrade request", () => {
    const settings = makeSettings();
    settings.install.default_scope = "machine";
    settings.install.default_mode = "silent";
    settings.install.accept_package_agreements = true;
    settings.install.skip_dependencies = true;

    // `default_scope` must not leak into an upgrade: scope comes from the candidate.
    const request = buildUpgradeRequest(makeUpgrade({ scope: "unknown" }), settings);
    expect(request).toEqual({
      action: "upgrade",
      package: { provider: "fake", id: "Git.Git", source: null },
      version: "2.47.1",
      scope: "any",
      mode: "silent",
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("builds upgrade_all requests with explicit targets or null", () => {
    expect(buildUpgradeAllRequest("fake", null)).toEqual({
      action: "upgrade_all",
      provider: "fake",
      targets: null,
    });
    const targets = [{ provider: "fake", id: "Git.Git", source: null }];
    expect(buildUpgradeAllRequest("fake", targets)).toEqual({
      action: "upgrade_all",
      provider: "fake",
      targets,
    });
  });
});

describe("buildElevatedRetryRequest", () => {
  const requiresElevation = {
    code: "requires_elevation",
    message: "administrator rights required",
    retryable: false,
  };

  function localFailure(overrides: Parameters<typeof makeJob>[0] = {}) {
    return makeJob({
      state: "failed",
      execution: "local",
      error: requiresElevation,
      ...overrides,
    });
  }

  function customSettings() {
    const settings = makeSettings();
    settings.install.default_mode = "silent";
    settings.install.accept_package_agreements = true;
    settings.install.skip_dependencies = true;
    return settings;
  }

  it("rebuilds a machine-scope install request from current settings", () => {
    const target = fakeRef("Git.Git", "winget", "winget");
    const job = localFailure({ action: "install", target });
    expect(canElevatedRetry(job)).toBe(true);
    expect(buildElevatedRetryRequest(job, customSettings())).toEqual({
      action: "install",
      package: target,
      version: null,
      scope: "machine",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("rebuilds a machine-scope uninstall request", () => {
    const target = fakeRef("7zip.7zip");
    const job = localFailure({ action: "uninstall", target });
    expect(buildElevatedRetryRequest(job, customSettings())).toEqual({
      action: "uninstall",
      package: target,
      scope: "machine",
      mode: "silent",
    });
  });

  it("rebuilds a machine-scope upgrade request for the latest available version", () => {
    const target = fakeRef("Mozilla.Firefox");
    const job = localFailure({ action: "upgrade", target });
    expect(buildElevatedRetryRequest(job, customSettings())).toEqual({
      action: "upgrade",
      package: target,
      version: null,
      scope: "machine",
      mode: "silent",
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("falls back to default mode/agreements/skip when settings are missing", () => {
    const target = fakeRef("Git.Git");
    const job = localFailure({ action: "install", target });
    expect(buildElevatedRetryRequest(job, null)).toEqual({
      action: "install",
      package: target,
      version: null,
      scope: "machine",
      mode: "default",
      install_location: null,
      accept_package_agreements: false,
      skip_dependencies: false,
    });
    expect(buildElevatedRetryRequest(job, undefined)).toMatchObject({ scope: "machine", mode: "default" });
  });

  it("returns null when the job has no target", () => {
    const noTarget = localFailure({ target: null });
    expect(canElevatedRetry(noTarget)).toBe(false);
    expect(buildElevatedRetryRequest(noTarget, customSettings())).toBeNull();
    const declinedNoTarget = makeJob({
      state: "failed",
      execution: "elevated",
      target: null,
      error: { code: "helper_uac_declined", message: "declined", retryable: false },
    });
    expect(canElevatedRetry(declinedNoTarget)).toBe(false);
    expect(buildElevatedRetryRequest(declinedNoTarget, customSettings())).toBeNull();
  });

  it("does not retry elevated jobs that failed with requires_elevation", () => {
    const job = localFailure({ execution: "elevated" });
    expect(canElevatedRetry(job)).toBe(false);
    expect(buildElevatedRetryRequest(job, customSettings())).toBeNull();
  });

  it("retries an elevated job whose UAC prompt was declined", () => {
    const target = fakeRef("Git.Git");
    const job = makeJob({
      state: "failed",
      execution: "elevated",
      action: "install",
      target,
      error: { code: "helper_uac_declined", message: "UAC declined", retryable: false },
    });
    expect(canElevatedRetry(job)).toBe(true);
    expect(buildElevatedRetryRequest(job, makeSettings())).toMatchObject({
      action: "install",
      package: target,
      scope: "machine",
      version: null,
    });
  });

  it("returns null for other errors, other actions and non-applicable scopes", () => {
    expect(
      buildElevatedRetryRequest(
        localFailure({ error: { code: "helper_not_found", message: "missing", retryable: false } }),
        customSettings(),
      ),
    ).toBeNull();
    expect(
      buildElevatedRetryRequest(
        localFailure({ error: { code: "blocked_by_policy", message: "policy", retryable: false } }),
        customSettings(),
      ),
    ).toBeNull();
    expect(
      buildElevatedRetryRequest(
        makeJob({ action: "pin", state: "failed", error: requiresElevation }),
        customSettings(),
      ),
    ).toBeNull();
    expect(
      buildElevatedRetryRequest(
        makeJob({ state: "failed", execution: "elevated", error: null }),
        customSettings(),
      ),
    ).toBeNull();
  });
});

describe("agreements_required helpers", () => {
  function agreementsJob(
    details: unknown,
    overrides: Parameters<typeof makeJob>[0] = {},
  ) {
    return makeJob({
      action: "install",
      state: "failed",
      execution: "local",
      target: fakeRef("7zip.7zip", "winget", "winget"),
      error: {
        code: "agreements_required",
        message: "package agreements not accepted",
        retryable: false,
        // Mirrors `JobErrorDto.details` (serialized provider error).
        details: details as never,
      },
      ...overrides,
    });
  }

  function packageAgreementsDetails() {
    return {
      agreements_required: {
        kind: "package",
        package: fakeRef("7zip.7zip", "winget", "winget"),
        source_id: null,
      },
    };
  }

  function sourceAgreementsDetails() {
    return {
      agreements_required: {
        kind: "source",
        package: null,
        source_id: "msstore",
      },
    };
  }

  function agreementSettings() {
    return makeSettings({
      install: {
        default_scope: "user",
        default_mode: "silent",
        accept_package_agreements: false,
        accept_source_agreements: false,
        auto_refresh_sources: false,
        skip_dependencies: true,
      },
    });
  }

  it("reads the agreement kind from JobError.details (object or JSON string)", () => {
    expect(agreementsKind(agreementsJob(packageAgreementsDetails()))).toBe("package");
    expect(agreementsKind(agreementsJob(sourceAgreementsDetails()))).toBe("source");
    // `details` can also arrive as a JSON string.
    expect(agreementsKind(agreementsJob(JSON.stringify(packageAgreementsDetails())))).toBe(
      "package",
    );
    expect(agreementsKind(agreementsJob(JSON.stringify(sourceAgreementsDetails())))).toBe(
      "source",
    );
  });

  it("returns null for missing, malformed or unrelated details", () => {
    expect(agreementsKind(agreementsJob(null))).toBeNull();
    expect(agreementsKind(agreementsJob(undefined))).toBeNull();
    expect(agreementsKind(agreementsJob({}))).toBeNull();
    expect(agreementsKind(agreementsJob({ agreements_required: null }))).toBeNull();
    expect(agreementsKind(agreementsJob({ agreements_required: { kind: "other" } }))).toBeNull();
    expect(agreementsKind(agreementsJob("{not valid json"))).toBeNull();
    expect(agreementsKind(agreementsJob(packageAgreementsDetails(), { error: null }))).toBeNull();
    expect(
      agreementsKind(
        agreementsJob(packageAgreementsDetails(), {
          error: { code: "requires_elevation", message: "admin", retryable: false },
        }),
      ),
    ).toBeNull();
  });

  it("allows retry only for package agreements on install/upgrade jobs with a target", () => {
    const install = agreementsJob(packageAgreementsDetails());
    expect(canAgreementsRetry(install)).toBe(true);
    expect(canAgreementsRetry({ ...install, action: "upgrade" })).toBe(true);
    expect(canAgreementsRetry({ ...install, action: "uninstall" })).toBe(false);
    expect(canAgreementsRetry({ ...install, target: null })).toBe(false);
    expect(canAgreementsRetry(agreementsJob(sourceAgreementsDetails()))).toBe(false);
    expect(
      canAgreementsRetry(
        agreementsJob(sourceAgreementsDetails(), { error: { code: "blocked_by_policy", message: "x", retryable: false } }),
      ),
    ).toBe(false);
  });

  it("rebuilds a local install request accepting package agreements with settings defaults", () => {
    const job = agreementsJob(packageAgreementsDetails(), { execution: "local" });
    expect(buildAgreementsRetryRequest(job, agreementSettings())).toEqual({
      action: "install",
      package: fakeRef("7zip.7zip", "winget", "winget"),
      version: null,
      scope: "user",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("uses machine scope for elevated jobs (original scope is not in the snapshot)", () => {
    const job = agreementsJob(packageAgreementsDetails(), { execution: "elevated" });
    expect(buildAgreementsRetryRequest(job, agreementSettings())).toEqual({
      action: "install",
      package: fakeRef("7zip.7zip", "winget", "winget"),
      version: null,
      scope: "machine",
      mode: "silent",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: true,
    });
  });

  it("rebuilds an upgrade request accepting package agreements for the latest version", () => {
    const localUpgrade = agreementsJob(packageAgreementsDetails(), { action: "upgrade" });
    expect(buildAgreementsRetryRequest(localUpgrade, agreementSettings())).toEqual({
      action: "upgrade",
      package: fakeRef("7zip.7zip", "winget", "winget"),
      version: null,
      scope: "user",
      mode: "silent",
      accept_package_agreements: true,
      skip_dependencies: true,
    });

    const elevatedUpgrade = agreementsJob(packageAgreementsDetails(), {
      action: "upgrade",
      execution: "elevated",
    });
    expect(buildAgreementsRetryRequest(elevatedUpgrade, makeSettings())).toEqual({
      action: "upgrade",
      package: fakeRef("7zip.7zip", "winget", "winget"),
      version: null,
      scope: "machine",
      mode: "default",
      accept_package_agreements: true,
      skip_dependencies: false,
    });
  });

  it("falls back to safe defaults when settings are missing", () => {
    const job = agreementsJob(packageAgreementsDetails());
    expect(buildAgreementsRetryRequest(job, null)).toEqual({
      action: "install",
      package: fakeRef("7zip.7zip", "winget", "winget"),
      version: null,
      scope: "any",
      mode: "default",
      install_location: null,
      accept_package_agreements: true,
      skip_dependencies: false,
    });
    expect(buildAgreementsRetryRequest(job, undefined)).toMatchObject({
      scope: "any",
      mode: "default",
      accept_package_agreements: true,
    });
  });

  it("returns null for uninstall, source agreements and jobs without a target", () => {
    expect(
      buildAgreementsRetryRequest(
        agreementsJob(packageAgreementsDetails(), { action: "uninstall" }),
        agreementSettings(),
      ),
    ).toBeNull();
    expect(
      buildAgreementsRetryRequest(agreementsJob(sourceAgreementsDetails()), agreementSettings()),
    ).toBeNull();
    expect(
      buildAgreementsRetryRequest(
        agreementsJob(packageAgreementsDetails(), { target: null }),
        agreementSettings(),
      ),
    ).toBeNull();
  });
});
