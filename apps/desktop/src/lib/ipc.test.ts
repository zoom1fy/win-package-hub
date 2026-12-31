import { describe, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { makeJob } from "../test/fixtures";
import {
  describeApiError,
  describeCodeOnly,
  describeError,
  describeProviderReason,
} from "./errors";
import { IPC_FAILURE_CODE, IpcError, api, isApiError, unwrap, type ApiResult } from "./ipc";

describe("lib/ipc unwrap", () => {
  it("returns data for the ok branch", async () => {
    const result: ApiResult<number> = { status: "ok", data: 42 };
    await expect(unwrap(Promise.resolve(result))).resolves.toBe(42);
  });

  it("throws IpcError with code/retryable/details for the error branch", async () => {
    const pending: Promise<ApiResult<string>> = Promise.resolve({
      status: "error",
      error: {
        code: "conflict",
        message: "job is already running",
        retryable: true,
        details: { conflict: { id: "job-1" } },
      },
    });

    const error = await unwrap(pending).catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(IpcError);
    expect(error).toBeInstanceOf(Error);
    const ipcError = error as IpcError;
    expect(ipcError.name).toBe("IpcError");
    expect(ipcError.code).toBe("conflict");
    expect(ipcError.message).toBe("job is already running");
    expect(ipcError.retryable).toBe(true);
    expect(ipcError.details).toEqual({ conflict: { id: "job-1" } });
    expect(ipcError.toApiError()).toEqual({
      code: "conflict",
      message: "job is already running",
      retryable: true,
      details: { conflict: { id: "job-1" } },
    });
  });

  it("normalises missing details to null", async () => {
    const pending: Promise<ApiResult<null>> = Promise.resolve({
      status: "error",
      error: { code: "not_found", message: "missing", retryable: false },
    });
    const error = (await unwrap(pending).catch((caught: unknown) => caught)) as IpcError;
    expect(error.details).toBeNull();
  });

  it("wraps infrastructure rejections as ipc_failure", async () => {
    const pending = Promise.reject(new Error("IPC channel closed")) as Promise<ApiResult<string>>;
    const error = (await unwrap(pending).catch((caught: unknown) => caught)) as IpcError;
    expect(error).toBeInstanceOf(IpcError);
    expect(error.code).toBe(IPC_FAILURE_CODE);
    expect(error.message).toBe("IPC channel closed");
    expect(error.retryable).toBe(false);
    expect(error.details).toBeNull();
  });

  it("passes an existing IpcError through unchanged", () => {
    const original = new IpcError({ code: "timeout", message: "slow", retryable: true });
    expect(IpcError.fromUnknown(original)).toBe(original);
  });

  it("recognises ApiError-shaped objects", () => {
    expect(isApiError({ code: "timeout", message: "slow", retryable: true })).toBe(true);
    expect(isApiError({ code: "timeout" })).toBe(false);
    expect(isApiError(null)).toBe(false);
    expect(isApiError("timeout")).toBe(false);
  });
});

describe("lib/ipc api wrappers", () => {
  it("unwraps generated command results and forwards positional arguments", async () => {
    const job = makeJob({ id: "job-42" });
    const spy = vi.spyOn(commands, "cancelJob").mockResolvedValue({ status: "ok", data: job });

    await expect(api.cancelJob("job-42")).resolves.toEqual(job);
    expect(spy).toHaveBeenCalledWith("job-42");
  });

  it("turns a bindings error branch into a thrown IpcError", async () => {
    vi.spyOn(commands, "getJobLog").mockResolvedValue({
      status: "error",
      error: { code: "invalid_request", message: "bad uuid", retryable: false },
    });

    await expect(api.getJobLog("nope", 32768)).rejects.toMatchObject({
      name: "IpcError",
      code: "invalid_request",
      message: "bad uuid",
      retryable: false,
    });
    expect(commands.getJobLog).toHaveBeenCalledWith("nope", 32768);
  });
});

describe("lib/errors mapping", () => {
  it("maps stable codes to Russian titles and hints without parsing messages", () => {
    const info = describeError(
      new IpcError({ code: "requires_elevation", message: "HRESULT 0x80070005", retryable: false }),
    );
    expect(info.code).toBe("requires_elevation");
    expect(info.title).toBe("Нужны права администратора");
    expect(info.hint).toContain("повышением прав");
    expect(info.diagnostic).toBe("HRESULT 0x80070005");
    expect(info.retryable).toBe(false);
    expect(info.elevationRequired).toBe(true);
  });

  it("maps provider, runtime and shell codes", () => {
    expect(describeCodeOnly("installer_failed").title).toBe("Установщик завершился с ошибкой");
    expect(describeCodeOnly("installer_failed").hint).toContain("логе");
    expect(describeCodeOnly("download_failed", true).retryable).toBe(true);
    expect(describeCodeOnly("already_installed").title).toBe("Пакет уже установлен");
    expect(describeCodeOnly("provider_not_found").title).toBe("Провайдер не найден");
    expect(describeCodeOnly("not_retryable").title).toBe("Повтор невозможен");
    expect(describeCodeOnly("window_unavailable").title).toBe("Окно приложения недоступно");
    expect(describeCodeOnly("ipc_failure").title).toBe("Не удалось вызвать команду приложения");
    expect(describeCodeOnly("some_new_code").title).toBe("Неизвестная ошибка");
    expect(describeCodeOnly(null, false, "Своя ошибка").title).toBe("Своя ошибка");
  });

  it("maps interrupted.* job codes", () => {
    const info = describeCodeOnly("interrupted.helper_lost", true);
    expect(info.title).toBe("Задача прервана");
    expect(info.hint).toContain("повышенными правами");
  });

  it("accepts ApiError-shaped job errors and preserves the message as diagnostic", () => {
    const info = describeApiError({
      code: "blocked_by_policy",
      message: "installed by policy",
      retryable: false,
    });
    expect(info.title).toBe("Операция заблокирована политикой");
    expect(info.diagnostic).toBe("installed by policy");
  });

  it("falls back for plain errors and unknown values", () => {
    const fromError = describeError(new Error("boom"), "Не удалось сохранить");
    expect(fromError).toMatchObject({
      code: null,
      title: "Не удалось сохранить",
      hint: null,
      diagnostic: "boom",
      retryable: false,
      elevationRequired: false,
    });
    expect(describeError(undefined, "Фолбэк").diagnostic).toBeNull();
    expect(describeError("text failure").diagnostic).toBe("text failure");
  });

  it("localises provider status reason codes", () => {
    expect(describeProviderReason("app_installer_missing")).toContain("App Installer");
    expect(describeProviderReason("winmd_missing")).toContain("winmd");
    expect(describeProviderReason("custom_reason")).toBe("custom_reason");
  });
});
