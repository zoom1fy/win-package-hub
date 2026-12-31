import { describe, expect, it } from "vitest";
import { fakeRef, makeInstalled, makeJob, makeSettings, makeUpgrade } from "../test/fixtures";
import {
  buildElevatedRetryRequest,
  buildInstallRequest,
  buildUninstallRequest,
  buildUpgradeAllRequest,
  buildUpgradeRequest,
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

  it("builds a single upgrade request for the available version", () => {
    const request = buildUpgradeRequest(makeUpgrade({ scope: "user" }));
    expect(request).toEqual({
      action: "upgrade",
      package: { provider: "fake", id: "Git.Git", source: null },
      version: "2.47.1",
      scope: "user",
      mode: "silent",
      accept_package_agreements: false,
      skip_dependencies: false,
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
