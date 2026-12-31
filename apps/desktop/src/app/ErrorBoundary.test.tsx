import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "../lib/ipc";
import { ErrorBoundary } from "./ErrorBoundary";

function Boom(): never {
  throw new Error("boom render");
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("ErrorBoundary", () => {
  it("renders the fallback and reports the error to the backend", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const reportSpy = vi
      .spyOn(api, "reportFrontendError")
      .mockResolvedValue(null);

    render(
      <ErrorBoundary>
        <Boom />
      </ErrorBoundary>,
    );

    expect(screen.getByRole("heading", { name: "Что-то пошло не так" })).toBeInTheDocument();
    await waitFor(() => expect(reportSpy).toHaveBeenCalledTimes(1));
    expect(reportSpy.mock.calls[0]?.[0]).toMatchObject({
      message: "boom render",
      route: "/",
    });
    expect(typeof reportSpy.mock.calls[0]?.[0].stack).toBe("string");
    expect(reportSpy.mock.calls[0]?.[0].component_stack).toEqual(expect.any(String));
  });

  it("keeps showing the fallback when error reporting fails (e.g. outside Tauri)", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const reportSpy = vi
      .spyOn(api, "reportFrontendError")
      .mockRejectedValue(new Error("IPC unavailable"));

    render(
      <ErrorBoundary>
        <Boom />
      </ErrorBoundary>,
    );

    await waitFor(() => expect(reportSpy).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("heading", { name: "Что-то пошло не так" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Перезагрузить интерфейс" })).toBeInTheDocument();
  });
});
