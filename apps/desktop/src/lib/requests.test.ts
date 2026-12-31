import { describe, expect, it } from "vitest";
import { makeInstalled, makeUpgrade } from "../test/fixtures";
import {
  buildInstallRequest,
  buildUninstallRequest,
  buildUpgradeAllRequest,
  buildUpgradeRequest,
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
