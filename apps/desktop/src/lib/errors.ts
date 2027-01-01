// Mapping of machine-readable error codes -> Russian UI text/hints.
//
// The UI never parses `ApiError.message`; it maps `code` (stable, not localised) to a
// title and an optional hint/action. The raw diagnostic message is preserved separately
// for tooltips/details so it stays useful for bug reports.

import type { ApiError } from "../bindings";
import { IpcError, isApiError } from "./ipc";

export interface ErrorDescription {
  /** Machine-readable code when known (`null` for non-IPC failures). */
  code: string | null;
  /** Short localised title. */
  title: string;
  /** Localised hint explaining what the user can do. */
  hint: string | null;
  /** Raw diagnostic message (English, from the backend); never parsed, shown verbatim. */
  diagnostic: string | null;
  /** Whether repeating the same call may succeed without user action. */
  retryable: boolean;
  /** `requires_elevation` (or an interrupted job): UI offers an elevated retry in T4. */
  elevationRequired: boolean;
}

interface CodeInfo {
  title: string;
  hint?: string;
}

/**
 * Elevated helper failure codes (T4.2/T4.3). Used both for job error blocks and for the
 * helper state card on the Sources page / sidebar tooltip.
 */
const HELPER_CODE_MAP: Record<string, CodeInfo> = {
  helper_uac_declined: {
    title: "Подтверждение UAC отклонено",
    hint: "Запрос UAC был отклонён. Следующая операция с правами администратора снова запросит подтверждение.",
  },
  helper_not_found: {
    title: "Помощник повышения прав не найден",
    hint: "win-package-hub-helper.exe не найден рядом с приложением. Пересоберите или переустановите win-package-hub.",
  },
  helper_launch_failed: {
    title: "Не удалось запустить помощника",
    hint: "Проверьте, что win-package-hub-helper.exe доступен, и повторите операцию.",
  },
  helper_connect_timeout: {
    title: "Помощник не ответил вовремя",
    hint: "Подтвердите запрос UAC и повторите операцию.",
  },
  helper_handshake_failed: {
    title: "Ошибка согласования с помощником",
    hint: "Перезапустите приложение или переустановите win-package-hub.",
  },
  helper_version_mismatch: {
    title: "Версия помощника не совпадает",
    hint: "Версия win-package-hub-helper.exe не совпадает с приложением. Перезапустите приложение или переустановите win-package-hub.",
  },
  helper_protocol_error: {
    title: "Ошибка протокола помощника",
    hint: "Перезапустите приложение и повторите операцию.",
  },
  helper_timeout: {
    title: "Помощник не ответил вовремя",
    hint: "Операция с правами администратора выполнялась слишком долго. Попробуйте повторить её.",
  },
  helper_busy: {
    title: "Помощник занят другой операцией",
    hint: "Дождитесь завершения текущей операции с правами администратора и повторите.",
  },
  helper_lost: {
    title: "Связь с помощником потеряна",
    hint: "Операция могла прерваться. Проверьте установленные пакеты; следующая операция с правами администратора запустит помощника заново.",
  },
  helper_invalid_request: {
    title: "Некорректный запрос к помощнику",
    hint: "Проверьте параметры операции.",
  },
};

const CODE_MAP: Record<string, CodeInfo> = {
  ...HELPER_CODE_MAP,
  // Provider errors
  unavailable: {
    title: "Провайдер недоступен",
    hint: "Проверьте статус провайдера на странице «Источники» и повторите проверку.",
  },
  unsupported: {
    title: "Операция не поддерживается",
    hint: "Провайдер не поддерживает это действие.",
  },
  not_found: {
    title: "Пакет не найден",
    hint: "Возможно, пакет переименован или удалён из источника.",
  },
  already_installed: { title: "Пакет уже установлен" },
  agreements_required: {
    title: "Нужно принять условия",
    hint: "Примите условия использования пакета или источника и повторите операцию.",
  },
  requires_elevation: {
    title: "Нужны права администратора",
    hint: "Требуются права администратора — повторите операцию с повышением прав (от имени администратора).",
  },
  blocked_by_policy: {
    title: "Операция заблокирована политикой",
    hint: "Установка или удаление пакета запрещены групповой политикой или политикой источника.",
  },
  no_applicable_installer: {
    title: "Нет подходящего установщика",
    hint: "Для этой системы не найден подходящий установщик пакета.",
  },
  no_applicable_upgrade: {
    title: "Нет подходящего обновления",
    hint: "Для установленной версии не найден подходящий вариант обновления.",
  },
  download_failed: {
    title: "Не удалось загрузить установщик",
    hint: "Проверьте подключение к сети и повторите попытку.",
  },
  installer_failed: {
    title: "Установщик завершился с ошибкой",
    hint: "Подробности — в логе задачи.",
  },
  cancelled: { title: "Операция отменена" },
  timeout: {
    title: "Превышено время ожидания",
    hint: "Операция выполнялась слишком долго. Попробуйте повторить её.",
  },
  protocol_error: {
    title: "Ошибка протокола",
    hint: "Нарушен обмен с провайдером. Попробуйте повторить операцию.",
  },
  invalid_request: {
    title: "Некорректный запрос",
    hint: "Проверьте параметры операции.",
  },
  conflict: {
    title: "Конфликт с другой операцией",
    hint: "Дождитесь завершения активной операции с этим пакетом и повторите.",
  },
  // Runtime errors
  job_not_found: { title: "Задача не найдена" },
  batch_not_found: { title: "Группа задач не найдена" },
  provider_not_found: { title: "Провайдер не найден" },
  no_upgrades: { title: "Доступных обновлений нет" },
  not_retryable: {
    title: "Повтор невозможен",
    hint: "Эту задачу нельзя повторить автоматически — устраните причину ошибки.",
  },
  storage_error: {
    title: "Ошибка хранилища данных",
    hint: "Не удалось прочитать или записать данные приложения.",
  },
  io_error: { title: "Ошибка ввода-вывода" },
  serialization_error: { title: "Ошибка обработки данных" },
  shutdown: {
    title: "Приложение завершает работу",
    hint: "Дождитесь завершения текущих операций или перезапустите приложение.",
  },
  // Tauri shell errors
  window_unavailable: { title: "Окно приложения недоступно" },
  window_error: { title: "Ошибка окна приложения" },
  // Frontend-side IPC failure
  ipc_failure: {
    title: "Не удалось вызвать команду приложения",
    hint: "Проверьте, что приложение запущено, и повторите попытку.",
  },
};

const INTERRUPT_HINTS: Record<string, string> = {
  app_restart: "Приложение было перезапущено во время выполнения задачи.",
  app_exit: "Приложение завершилось во время выполнения задачи.",
  helper_lost: "Связь с помощником выполнения с повышенными правами потеряна.",
};

function describeCode(code: string, retryable: boolean, fallbackTitle?: string): ErrorDescription {
  if (code.startsWith("interrupted.")) {
    const reason = code.slice("interrupted.".length);
    return {
      code,
      title: "Задача прервана",
      hint: INTERRUPT_HINTS[reason] ?? "Выполнение задачи было прервано. Запустите её заново.",
      diagnostic: null,
      retryable,
      elevationRequired: false,
    };
  }
  const info = CODE_MAP[code];
  return {
    code,
    title: info?.title ?? fallbackTitle ?? "Неизвестная ошибка",
    hint: info?.hint ?? null,
    diagnostic: null,
    retryable,
    elevationRequired: code === "requires_elevation",
  };
}

/** Describes an error given its stable code (used for `ApiError` and `JobErrorDto`). */
export function describeCodeOnly(
  code: string | null | undefined,
  retryable = false,
  fallbackTitle?: string,
): ErrorDescription {
  if (!code) {
    return {
      code: null,
      title: fallbackTitle ?? "Неизвестная ошибка",
      hint: null,
      diagnostic: null,
      retryable,
      elevationRequired: false,
    };
  }
  return describeCode(code, retryable, fallbackTitle);
}

function asErrorLike(
  value: unknown,
): { code: string; message: string; retryable: boolean } | null {
  if (value instanceof IpcError) {
    return { code: value.code, message: value.message, retryable: value.retryable };
  }
  if (isApiError(value)) {
    return { code: value.code, message: value.message, retryable: value.retryable };
  }
  return null;
}

/** Maps any thrown value / `ApiError`-shaped object to a localised description. */
export function describeError(
  error: unknown,
  fallbackTitle = "Не удалось выполнить операцию",
): ErrorDescription {
  const like = asErrorLike(error);
  if (like) {
    const base = describeCode(like.code, like.retryable, fallbackTitle);
    return { ...base, diagnostic: like.message || null };
  }
  if (error instanceof Error) {
    return {
      code: null,
      title: fallbackTitle,
      hint: null,
      diagnostic: error.message || null,
      retryable: false,
      elevationRequired: false,
    };
  }
  if (typeof error === "string" && error.length > 0) {
    return {
      code: null,
      title: fallbackTitle,
      hint: null,
      diagnostic: error,
      retryable: false,
      elevationRequired: false,
    };
  }
  return {
    code: null,
    title: fallbackTitle,
    hint: null,
    diagnostic: null,
    retryable: false,
    elevationRequired: false,
  };
}

interface ProviderReasonInfo {
  text: string;
  hint: string;
}

const PROVIDER_REASONS: Record<string, ProviderReasonInfo> = {
  winmd_missing: {
    text: "Не найден компонент Windows.Management.Deployment (winmd).",
    hint: "Файл Microsoft.Management.Deployment.winmd должен лежать рядом с win-package-hub.exe. Переустановите или пересоберите приложение.",
  },
  app_installer_missing: {
    text: "App Installer (winget) не установлен или не зарегистрирован.",
    hint: "Установите или обновите App Installer из Microsoft Store и нажмите «Повторить проверку».",
  },
  worker_unavailable: {
    text: "Не удалось запустить рабочий поток winget.",
    hint: "Перезапустите приложение. Если ошибка повторяется, проверьте журнал приложения.",
  },
  com_activation_failed: {
    text: "Не удалось подключиться к COM-серверу winget.",
    hint: "Проверьте, что winget работает (команда winget --version в терминале), и повторите проверку.",
  },
  worker_failed: {
    text: "Сбой рабочего потока winget.",
    hint: "Повторите проверку или перезапустите приложение.",
  },
  timeout: {
    text: "Проверка состояния winget заняла слишком много времени.",
    hint: "Проверьте подключение к сети и повторите проверку.",
  },
  no_usable_sources: {
    text: "Нет доступных источников пакетов.",
    hint: "Проверьте список источников (winget source list) и повторите проверку.",
  },
  version_unavailable: {
    text: "Не удалось определить версию winget.",
    hint: "Обновите App Installer или проверьте работу команды winget --version.",
  },
  sources_unavailable: {
    text: "Не удалось получить список источников winget.",
    hint: "Проверьте подключение к сети и повторите проверку.",
  },
};

/** Localises a provider status `reason` code; unknown reasons are shown verbatim. */
export function describeProviderReason(reason: string): string {
  return PROVIDER_REASONS[reason]?.text ?? reason;
}

/** Actionable hint for a provider status `reason` code; `null` for unknown reasons. */
export function describeProviderReasonHint(reason: string): string | null {
  return PROVIDER_REASONS[reason]?.hint ?? null;
}

/**
 * Localised title/hint for an elevated-helper unavailable `code` (T4.2). Unknown codes
 * get a generic explanation instead of the raw diagnostic.
 */
export function describeHelperCode(code: string | null | undefined): { title: string; hint: string } {
  const info = code ? HELPER_CODE_MAP[code] : undefined;
  return {
    title: info?.title ?? "Помощник недоступен",
    hint:
      info?.hint ??
      "Не удалось запустить или подключиться к помощнику. Повторите операцию с правами администратора.",
  };
}

/** Helper for tests and call sites that only have an `ApiError`. */
export function describeApiError(error: ApiError, fallbackTitle?: string): ErrorDescription {
  return describeError(error, fallbackTitle);
}
