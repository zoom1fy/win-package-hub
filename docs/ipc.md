# IPC-контракт `win-package-hub` (Tauri 2 backend ↔ frontend)

Документ описывает контракт между Tauri-бэкендом (`apps/desktop/src-tauri`) и будущим
фронтендом (T1.4). Источник истины — код: DTO и `ApiError` в
`apps/desktop/src-tauri/src/ipc.rs`, команды в `src/commands.rs`, события в `src/events.rs`.
TypeScript-биндинги генерируются из этих типов в `apps/desktop/src/bindings.ts`
(`tauri-specta` 2.0.0 + `specta` 2.0.0) и **не редактируются руками**.

## 1. Общая схема

- Бэкенд — тонкий адаптер над `wingui-runtime` (`AppService`), состояние Tauri —
  `DesktopState { svc: AppService, data_dir, runtime_mode, ui_ready }`.
- Команды (`#[tauri::command]`) тонкие: извлекают `State<'_, DesktopState>` (или `AppHandle`)
  и вызывают `*_impl(&AppService, …)`; вся конвертация DTO и маппинг ошибок — в `*_impl`.
- Runtime-события (`EventEnvelope { seq, event }`) pump пересылает в WebView одним Tauri-событием
  `app://event` (payload — `EventEnvelopeDto`).
- Ошибки — типизированный `ApiError`; UI переводит `code` в текст/действия и **не парсит
  `message`**.
- Все DTO сериализуются в `snake_case` (поля и варианты enum'ов) — это ровно та же JSON-форма,
  что у runtime/core-типов (проверяется round-trip тестами в `ipc::tests`).

## 2. Событие `app://event`

Одно Tauri-событие `"app://event"`; payload:

```ts
type EventEnvelopeDto = {
  seq: number;          // глобальный монотонный счётчик, стартует с 1, не сбрасывается
  event: AppEventDto;
};

type AppEventDto =
  | { type: "job_updated"; data: JobSnapshotDto }
  | { type: "batch_updated"; data: BatchSnapshotDto }
  | { type: "data_changed"; data: { scope: DataScopeDto } }
  | { type: "provider_status_changed"; data: ProviderStatusDto }
  | { type: "helper_state_changed"; data: HelperStateDto }
  | { type: "settings_changed"; data: SettingsDto }
  | { type: "resync_required" };   // unit-вариант, без поля data
```

- `helper_state_changed` (T4.2) эмитится на каждом изменении состояния helper-соединения
  (`starting` → `active` / `unavailable`, `stop`/`restart`/idle-exit → `inactive`) и несёт
  полный `HelperStateDto` (см. §3). Фронт обновляет только `session.helperState` и курсор
  `seq`; инвалидация запросов и перезапрос snapshot не нужны (T4.3 добавит UI-индикаторы).

- `DataScopeDto`: `"installed" | "upgrades" | "sources" | "providers" | "history"`.
  `data_changed` — сигнал инвалидации кэша соответствующего датасета (TanStack Query).
- `job_updated` / `batch_updated` несут **полный** snapshot. `revision` начинается с `1` и растёт
  на каждом изменении; применять только snapshot с `revision` больше уже известной.
- Прогресс коалесится до ~10 Гц на job (в Tauri-режиме `progress_emit_interval = 50 мс`).
  **Логи через события не идут** — UI опрашивает `get_job_log` при открытой панели лога.
- При лаге broadcast-буфера (`RecvError::Lagged`) pump вызывает `EventBus::recv_or_resync`:
  шина вычитывает устаревший backlog и эмитит `resync_required` (со следующим `seq`), который
  приходит в WebView как обычный конверт. Вызывать голый `rx.recv()` в обход
  `recv_or_resync` нельзя.
- Транспорт best-effort: события, отправленные до подписки WebView, не доигрываются — их
  состояние покрывает `app_snapshot()`.

Подписка во фронтенде (через сгенерированные биндинги):

```ts
import { events } from "./bindings";

const unlisten = await events.appEvent.listen((e) => {
  const { seq, event } = e.payload;
  // ...
});
```

`bindings.ts` импортирует `@tauri-apps/api/core` и `@tauri-apps/api/event`, поэтому в T1.4 нужна
зависимость `@tauri-apps/api` v2.

### Порядок инициализации фронтенда

1. `await events.appEvent.listen(handler)` — подписаться **до** первого запроса snapshot.
2. `const snap = unwrap(await commands.appSnapshot())` — получить `AppSnapshotDto`:
   `{ seq, providers, active_jobs, batches, helper_state, settings }`.
3. Применить snapshot как базовое состояние; **отбрасывать события с `seq <= snap.seq`**
   (запомнить `lastSeq = snap.seq`, применять только `seq > lastSeq`).
4. `await commands.uiReady()` — показать и сфокусировать скрытое окно `main`.
   Если фронт не вызвал `ui_ready` за 3 с (ошибка загрузки/скрипта), бэкенд сам покажет окно
   (fallback-таймер), чтобы приложение не осталось невидимым.
5. На `resync_required`: снова `app_snapshot()`, заменить состояние jobs/batches/settings/
   providers/helper_state, `lastSeq = snap.seq`, инвалидировать все query-кэши (данные каталога
   могли измениться, пока события терялись). События с `seq <= snap.seq`, пришедшие после,
   отбросить.

## 3. Команды

Все команды — `async`, возвращают `Result<T, ApiError>`. В сгенерированных биндингах имена
accessor'ов — `camelCase`, IPC-имена — `snake_case` (Tauri сам переименовывает аргументы в
`camelCase`: `job_id` → `jobId`, `tail_bytes` → `tailBytes`).

| IPC-имя (`commands.*`) | Аргументы (TS) | Результат `data` |
|---|---|---|
| `ui_ready` → `uiReady()` | — | `null` |
| `app_snapshot` → `appSnapshot()` | — | `AppSnapshotDto` |
| `get_settings` → `getSettings()` | — | `SettingsDto` |
| `update_settings` → `updateSettings(settings)` | `settings: SettingsDto` | `SettingsDto` (сохранённое значение) |
| `search_packages` → `searchPackages(req)` | `req: SearchRequestDto` | `SearchResultDto` |
| `get_package_details` → `getPackageDetails(provider, _package)` | `provider: string`, `package: PackageRefDto` | `PackageDetailsDto` |
| `list_installed` → `listInstalled(req)` | `req: ListInstalledRequestDto` | `InstalledPackageDto[]` |
| `list_upgrades` → `listUpgrades(req)` | `req: ListUpgradesRequestDto` | `UpgradeCandidateDto[]` |
| `list_sources` → `listSources(provider)` | `provider: string` | `SourceInfoDto[]` |
| `refresh_provider_status` → `refreshProviderStatus(provider)` | `provider: string` | `ProviderStatusDto` |
| `helper_stop` → `helperStop()` | — | `HelperStateDto` (`inactive`) |
| `helper_restart` → `helperRestart()` | — | `HelperStateDto` (`inactive`) |
| `submit_job` → `submitJob(req)` | `req: SubmitRequestDto` | `SubmitResultDto` |
| `cancel_job` → `cancelJob(jobId)` | `jobId: string` (UUID) | `JobSnapshotDto` |
| `cancel_batch` → `cancelBatch(batchId)` | `batchId: string` (UUID) | `BatchSnapshotDto` |
| `retry_job` → `retryJob(jobId)` | `jobId: string` (UUID) | `SubmitResultDto` |
| `list_jobs` → `listJobs()` | — | `JobSnapshotDto[]` (только активные, в порядке отправки) |
| `get_job` → `getJob(jobId)` | `jobId: string` (UUID) | `JobSnapshotDto` (активный, недавний или из истории) |
| `list_batches` → `listBatches()` | — | `BatchSnapshotDto[]` (батчи текущей сессии) |
| `get_batch` → `getBatch(batchId)` | `batchId: string` (UUID) | `BatchSnapshotDto` |
| `list_history` → `listHistory(query)` | `query: HistoryQueryDto` (`{}` = defaults) | `HistoryPageDto` |
| `get_job_log` → `getJobLog(jobId, tailBytes)` | `jobId: string`, `tailBytes: number \| null` | `string` |
| `get_diagnostics` → `getDiagnostics()` | — | `DiagnosticsDto` (структурированные поля + `text`) |
| `export_diagnostics` → `exportDiagnostics()` | — | `ExportDiagnosticsResultDto` (`saved`, `path?`, `bytes`) |
| `open_logs_folder` → `openLogsFolder()` | — | `null` |
| `report_frontend_error` → `reportFrontendError(payload)` | `payload: FrontendErrorDto` | `null` |

Примечания:

- `getPackageDetails(provider, _package)`: аргумент `provider` обязателен и должен совпадать с
  `package.provider`, иначе `ApiError { code: "invalid_request" }`. В TS параметр называется
  `_package` (зарезервированное слово `package`), вызов позиционный.
- `listInstalled` / `listUpgrades`: `{ provider?: string | null, force?: boolean }`;
  `provider = null`/не задан — все зарегистрированные провайдеры (агрегация),
  `provider = "<id>"` — только этот провайдер (неизвестный id → `provider_not_found`),
  `force = true` — обойти кэш запроса.
- `listSources(provider)` (U1): только чтение настроенных источников провайдера (без кэша).
  Возвращает `SourceInfoDto[]`; `name` источника — ровно то значение, которое принимает
  `SearchQueryDto.sources` (для `winget` это `winget`, `msstore`, `winget-font`, …).
  Неизвестный провайдер → `provider_not_found`, некорректный id → `invalid_request`;
  провайдер без поддержки (default-реализация `PackageProvider::sources`, например
  `MinimalProvider`) → `unsupported`. Добавление/удаление/обновление источников и согласия
  остаются на T5.1 (`CapabilitiesDto.source_management` пока `false`).
- `getJobLog`: `tailBytes = null` — весь лог; число — не более N байт с конца (UTF-8-safe).
  Неизвестный/ещё не писавший лог job возвращает `""` (без ошибки), некорректный UUID —
  `invalid_request`.
- `helperStop()` / `helperRestart()` (T4.2): останавливают elevated helper (`Shutdown`,
  ожидание выхода до 3 с, затем terminate) и возвращают `{ state: "inactive" }`. Если helper
  не запущен — no-op. Пока активен elevated job (`waiting_for_elevation`/`running`/
  `cancelling`), возвращается `ApiError { code: "conflict", retryable: false }`. `restart`
  сейчас равен `stop`: следующий machine-job лениво запустит helper заново (UAC снова);
  предзапуска нет.
- `cancelJob` идемпотентен: для уже завершённого job возвращается его финальный snapshot.
  Для `queued` job сразу `cancelled`; для `waiting_for_elevation` (запуск helper/UAC/ожидание
  `Accepted`) и `running` — `cancelling`, затем `cancelled` (у elevated job'а — после
  `Cancel` helper'у и терминального кадра; хелпер при отмене во время запуска не остаётся
  висеть).
- `retryJob` создаёт **новый** job из сохранённого запроса; допустим только для `Failed` с
  `retryable: true`, иначе `not_retryable`.
- `listHistory`: все поля `HistoryQueryDto` необязательны (`limit` по умолчанию 50, максимум
  500; `offset` 0; фильтры `provider`, `state`, `action`, `text`, `batch_id`). Сортировка —
  новые сначала.
- `updateSettings` принимает **полный** `SettingsDto` (включая `schema_version: 1`; удобно
  взять текущий из `getSettings()`/`appSnapshot().settings` и изменить нужные поля).
  Ошибка валидации → `invalid_request`, настройки не меняются. Если изменились
  `history`-поля, retention сразу применяется к истории/логам (`prune_history_now`), ошибки
  prune логируются как `warn` и не отменяют сохранение настроек.
- `getDiagnostics`: собирает отчёт best-effort (никогда не падает; проблемы сбора попадают в
  `warnings`): версия приложения, ОС (Windows build), `data_dir`, `log_dir`/`job_log_dir`,
  список файлов `logs/win-package-hub.log.*`, версия схемы БД, настройки, провайдеры (id/status/
  capabilities), `helper_state`, `settings_load_warning`, число активных job'ов, до 20
  последних `failed`/`interrupted` job'ов, хвост приложения-лога (~16 КБ / 200 строк) и
  готовый UTF-8 текст отчёта в `text`.
- `exportDiagnostics`: собирает диагностику, открывает нативный диалог сохранения **в Rust**
  (`rfd::FileDialog`, фильтр `*.txt`, имя `win-package-hub-diagnostics.txt`) и пишет `text` в UTF-8.
  Отмена диалога → `{ saved: false, path: null, bytes: 0 }`; путь никогда не приходит из
  WebView. Ошибка записи → `ApiError { code: "io_error" }`.
- `openLogsFolder`: открывает `<data_dir>/logs` в Проводнике (`explorer.exe <path>`,
  аргумент формируется только из `DesktopState.data_dir`); ошибки → `io_error`.
- `reportFrontendError`: payload `{ message, stack?, component_stack?, route? }`; каждое поле
  обрезается до 16 КБ (UTF-8-safe), затем пишется `tracing::error!(kind = "frontend", route,
  message, stack, component_stack, "frontend error reported")`; всегда `null` (ok).
  `ErrorBoundary` вызывает его fire-and-forget (`.catch(() => {})`), чтобы fallback-экран не
  ломался вне Tauri.

### Формы запросов

```jsonc
// SearchRequestDto
{ "provider": "fake",
  "query": { "text": "git", "sources": null, "limit": 50, "exact_id": false } }

// SubmitRequestDto — install / uninstall / upgrade: internally tagged by "action"
{ "action": "install",
  "package": { "provider": "fake", "id": "7zip.7zip", "source": null },
  "version": null, "scope": "any", "mode": "default", "install_location": null,
  "accept_package_agreements": false, "skip_dependencies": false }
{ "action": "uninstall", "package": { … }, "scope": "any", "mode": "default" }
{ "action": "upgrade", "package": { … }, "version": null, "scope": "any", "mode": "default",
  "accept_package_agreements": false, "skip_dependencies": false }
{ "action": "upgrade_all", "provider": "fake", "targets": null }   // targets может отсутствовать
```

`scope`: `any | user | machine`; `mode`: `default | silent | interactive`.
`upgrade_all` с `targets: null` обновляет все доступные апгрейды провайдера и создаёт батч
(`SubmitResultDto.batch != null`); `targets` — опциональное подмножество `PackageRefDto[]`.

### Ключевые DTO

- `PackageRefDto { provider: string; id: string; source?: string | null }`.
- `SourceInfoDto { id: string; name: string; type: string; argument?: string | null; explicit: boolean }`
  — 1:1 с `wingui_core::SourceInfo`; `kind` сериализуется как `type`, `argument` в JSON всегда
  присутствует (`null`, если не задан); `name` — имя источника для `SearchQueryDto.sources`,
  `explicit: true` — источник явно настроен пользователем.
- `JobStateDto`: `"queued" | "waiting_for_elevation" | "running" | "cancelling" | "succeeded" |
  "failed" | "cancelled" | { interrupted: { reason: "app_restart" | "app_exit" | "helper_lost" } }`.
- `ProviderStatusDto` — тег `state`: `{ state: "checking" }`,
  `{ state: "ready", id, name, version, cli_available } & ProviderInfoDto`,
  `{ state: "degraded", reason, details? }`, `{ state: "unavailable", reason, details? }`.
- `HelperStateDto` — тег `state`: `{ state: "inactive" }`, `{ state: "starting" }` (запуск
  helper/UAC/подключение/handshake), `{ state: "active", version, winget_version?, pid? }`,
  `{ state: "unavailable", code, message }`. `AppSnapshotDto.helper_state` содержит текущее
  состояние. Коды `unavailable`: `helper_uac_declined`, `helper_not_found`,
  `helper_launch_failed`, `helper_connect_timeout`, `helper_handshake_failed`,
  `helper_version_mismatch`, `helper_protocol_error`, `helper_timeout`, `helper_lost`,
  `helper_busy`.
- Маршрутизация (T4.2): `install`/`uninstall`/`upgrade` с `scope: "machine"` получают
  `execution: "elevated"` и исполняются helper'ом (провайдер в процессе `win-package-hub.exe` не
  вызывается); `user`/`any` — `execution: "local"`. `UpgradeAll` берёт scope из кандидата
  (`user → user`, `machine → machine` → elevated, `unknown → any` → local).
- Elevated job: `queued → waiting_for_elevation` (запуск helper/UAC/handshake/ожидание
  `Accepted`) `→ running` (после `Accepted`) `→ succeeded | failed | cancelled`, либо
  `interrupted { reason: "helper_lost" }` при обрыве соединения/потере helper'а. Соединение
  с helper'ом переиспользуется между job'ами (один UAC на серию); после успеха, отмены или
  терминальной ошибки helper'а (`installer_failed`, `requires_elevation`, ...) соединение
  остаётся `active`; после `helper_lost`/`busy`/protocol/timeout — сбрасывается, состояние
  `unavailable`, следующий job запускает helper заново. Прогресс/логи/отмена проксируются как
  у локальных job'ов (префикс `[stdout]`/`[stderr]`/`[system]` из `LogChunk` снимается один раз).
  Во время долгого job'а брокер шлёт `Ping` каждые 10 с (idle-timeout helper'а — 10 мин).
- `JobSnapshotDto`: `id`, `batch_id?`, `provider`, `action`, `target?`, `title`, `state`,
  `progress { phase?, fraction?, bytes?, total?, message?, updated_at }`, `execution`
  (`"local" | "elevated"`), `revision`, `created_at`, `started_at?`, `finished_at?`, `error?`,
  `outcome?`. `JobErrorDto { code, message, retryable, details? }` (у прерванных job'ов
  `code = "interrupted.app_exit"` и т.п.).
- `BatchSnapshotDto`: `id`, `kind: "upgrade_all"`, `provider`, `job_ids`, `state`
  (`queued | running | completed | completed_with_errors | cancelled`), `total`, `done`,
  `succeeded`, `failed`, `cancelled`, `created_at`, `finished_at?`, `revision`.
- `ProviderSnapshotDto { id, status: ProviderStatusDto, capabilities: CapabilitiesDto }`.
- `HistoryPageDto { items: JobSnapshotDto[], total: number }`.
- `SettingsDto { schema_version, install, ui, history, advanced }` — поля 1:1 с
  `wingui_runtime::Settings`.
- `DiagnosticsDto`: `generated_at`, `app_version`, `os`, `runtime_mode`, `data_dir`,
  `log_dir`, `job_log_dir`, `log_files: string[]`, `db_schema_version?`, `settings`,
  `providers: ProviderSnapshotDto[]`, `helper_state`, `settings_load_warning?`,
  `active_jobs: number`, `recent_failures: DiagnosticsFailureDto[]`, `warnings: string[]`,
  `app_log_tail: string`, `text: string`.
  `DiagnosticsFailureDto { id, action, provider, target?, state, error_code?, error_message?,
  created_at, finished_at? }`.
- `ExportDiagnosticsResultDto { saved: boolean; path?: string | null; bytes: number }`.
- `FrontendErrorDto { message: string; stack?: string | null; component_stack?: string | null;
  route?: string | null }`.
- ID (`JobId`/`BatchId`) — строки UUID; `provider` — строка (`"fake"` в текущем режиме);
  версии — непрозрачные строки; временные метки — RFC 3339 UTC (`...Z`).
- `Option`-поля в JSON всегда присутствуют как `null` (или отсутствуют во входных DTO, где
  есть serde-default); в TS они объявлены как `field?: T | null`.
- `u64`/`usize` (`seq`, `revision`, `bytes`, `total`, `HistoryPageDto.total`) в TS — `number`
  (JSON-транспорт не имеет bigint; значения заведомо < 2^53). Экспорт включён опцией
  tauri-specta `dangerously_cast_bigints_to_number()`.

## 4. `ApiError` и коды

```ts
type ApiError = {
  code: string;          // стабильный машинный код, не локализуется
  message: string;       // английская диагностика (логи/тултипы), НЕ парсить
  retryable: boolean;    // повтор того же вызова может помочь без действий пользователя
  details?: Value | null; // структурированные детали (для ошибок провайдера — сериализованный ProviderError)
};
```

Конвертация — одна: `impl From<AppError> for ApiError` (`code = AppError::code()`,
`retryable = AppError::is_retryable()`, `details = AppError::details()`).

Коды `AppError` (провайдерские): `unavailable`, `unsupported`, `not_found`,
`already_installed`, `agreements_required`, `requires_elevation`, `blocked_by_policy`,
`no_applicable_installer`, `no_applicable_upgrade`, `download_failed`, `installer_failed`,
`cancelled`, `timeout`, `protocol_error`, `invalid_request`, `conflict`.
Коды `AppError` (runtime): `job_not_found`, `batch_not_found`, `provider_not_found`, `conflict`,
`invalid_request`, `no_upgrades`, `not_retryable`, `storage_error`, `io_error`,
`serialization_error`, `unsupported`, `shutdown`.
Коды Tauri-слоя: `invalid_request` (некорректный UUID/несогласованные аргументы до вызова
runtime), `window_unavailable` (нет окна `main`), `window_error` (ошибка `show`/`set_focus`).

`retryable: true` — только у `download_failed`, `timeout`, `protocol_error`, `conflict`
(провайдерские); `requires_elevation` — **не** retryable (UI предлагает действие «Повторить от
имени администратора», T4).

Ошибки elevated job'ов (T4.2) попадают в `JobSnapshotDto.error` (`JobErrorDto { code, message,
retryable, details? }`), а не в `ApiError` (`helper_stop`/`helper_restart` при активном job'е
возвращают `ApiError.code = "conflict"`):

- `helper_uac_declined` (UAC отклонён; `retryable: false`), `helper_not_found` (нет
  `win-package-hub-helper.exe`; `false`), `helper_launch_failed` (`true`), `helper_connect_timeout`
  (`true`), `helper_timeout` (таймаут `Accepted`/handshake/отмены; `true`),
  `helper_busy` (`true`), `helper_protocol_error` (`false`), `helper_handshake_failed`
  (`false`), `helper_version_mismatch` (`false`).
- `interrupted.helper_lost` + state `{ interrupted: { reason: "helper_lost" } }` (`retryable:
  false`); после него runtime планирует refresh installed/upgrades (установка могла частично
  пройти) и `DataChanged`.
- Терминальные ошибки helper'а (например `installer_failed`, `requires_elevation`,
  `blocked_by_policy`, `agreements_required`, `no_applicable_installer`) сохраняют `code`,
  `message`, `retryable` и `details` (сериализованный `ProviderError`), как у локального
  провайдера; `invalid_request` — `retryable: false`.
- `retryJob` разрешён только при `retryable: true` (`helper_launch_failed`,
  `helper_connect_timeout`, `helper_timeout`, `helper_busy` и retryable-ошибки helper'а);
  для `helper_uac_declined`/`helper_version_mismatch`/`helper_not_found`/`helper_lost`/shutdown —
  `not_retryable`.

Примеры `details`:

```jsonc
// code = "installer_failed"
{ "installer_failed": { "hresult": -2147024894, "exit_code": 1603, "message": "msi failed" } }
// code = "requires_elevation"
{ "requires_elevation": { "package": { "provider": "winget", "id": "Git.Git", "source": "winget" } } }
// code = "not_found"
{ "not_found": { "package": { "provider": "fake", "id": "Nope.Nope", "source": null } } }
```

## 5. Сгенерированные биндинги (`apps/desktop/src/bindings.ts`)

- Генерируются `tauri-specta` 2.0.0 из `build_specta_builder()` в `src/lib.rs`.
- Режим ошибок — `ErrorHandlingMode::Result`: каждая команда возвращает
  `Promise<{ status: "ok"; data: T } | { status: "error"; error: ApiError }>`, а не бросает
  `ApiError`. Исключения (reject) возможны только для инфраструктурных сбоев (например,
  несериализуемые аргументы вызова); в `typedError` они пробрасываются как `Error`.
  Рекомендуемый хелпер в `lib/ipc.ts` (T1.4):

  ```ts
  import { commands } from "../bindings";
  export type ApiResult<T> = { status: "ok"; data: T } | { status: "error"; error: ApiError };

  export async function call<T>(p: Promise<ApiResult<T>>): Promise<T> {
    const r = await p;
    if (r.status === "error") throw r.error; // или вернуть discriminated union в UI-слой
    return r.data;
  }
  ```

- `export const commands` — команды (`uiReady`, `appSnapshot`, …); каждый вызов принимает
  последним необязательный `options?: InvokeOptions`.
- `export const events = { appEvent: makeEvent<EventEnvelopeDto, EventEnvelopeDto>("app://event") }`
  — `events.appEvent.listen(cb)` / `once(cb)`; `cb` получает Tauri `Event` с `payload`.
- `export const tauriEvents` — встроенные события Tauri (можно не использовать).
- Типы: по одному `export type X` на DTO (фазы serde отключены — `disable_serde_phases()`),
  плюс `Value` для `serde_json::Value`, `ApiError`, `AppEventDto`, `EventEnvelopeDto`,
  `HelperStateDto`, `Value` и рантайм `typedError`/`makeEvent` в хвосте файла.
- `HelperStateDto` (`active`) использует `skip_serializing_if` для `winget_version`/`pid`:
  в JSON отсутствие поля означает `None`; в TS это `winget_version?: string | null`,
  `pid?: number | null`.
- Перегенерация после изменения команд/событий/DTO:

  ```powershell
  cargo test -p wingui-desktop export_bindings
  ```

  Тест `export_bindings_file` одновременно перезаписывает `apps/desktop/src/bindings.ts`
  (только при изменениях) и проверяет наличие всех имён команд, `app://event` и ключевых типов.
  Для генерации нужен существующий каталог `apps/desktop/dist/` (сейчас там placeholder
  `index.html`, каталог в `.gitignore`; T1.4 заменит его настоящей сборкой Vite).

## 6. Tauri-конфигурация, окно, безопасность

- `tauri.conf.json` (schema v2): `productName: "win-package-hub"`, identifier `com.winpackagehub.desktop`,
  version `0.1.0`; `devUrl: "http://localhost:1420"`, `frontendDist: "../dist"`,
  `beforeDevCommand: "npm run dev"`, `beforeBuildCommand: "npm run build"`.
- Окно `main`: 1280×820 (min 1000×680), `center`, `resizable`, **`visible: false`** — показывается
  командой `ui_ready` (show + unminimize + set_focus) или fallback-таймером через 3 с.
- `bundle.active = false` (установщик — T6.1); `bundle.icon` — `icons/32x32.png`,
  `icons/128x128.png`, `icons/icon.png` и мультиразмерный `icons/icon.ico` в стиле SIGNAL
  (графитовая плитка с изометрическим кубом-посылкой: лаймовая верхняя грань, бумажная левая,
  каменная правая; генерируется `scripts/gen-icons.ps1`, используется для окна и трея).
- Capabilities: `capabilities/default.json` — только окно `main` и `["core:default"]`
  (включает `core:event:default`: listen/unlisten/emit/emit-to). Никаких shell/fs/dialog/opener/
  updater плагинов нет; все привилегированные операции — через типизированные команды.
- CSP (production): `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
  img-src 'self' data: asset: http://asset.localhost; connect-src ipc: http://ipc.localhost`.
  Tauri сам добавляет nonce/хэши для своих инжектируемых скриптов. Инлайн-скриптов в
  production-сборке быть не должно (Vite собирает внешние module-скрипты).
- `devCsp` (для `tauri dev`): то же + `'unsafe-inline'` в `script-src` и
  `http://localhost:1420 ws://localhost:1420` в `connect-src`. При `tauri dev` WebView грузит
  страницу с Vite-сервера (`devUrl`), и CSP-инъекция Tauri применяется только к ассетам,
  отдаваемым самим Tauri; если Vite/React Refresh всё же упрётся в CSP — ослаблять **только
  `devCsp`**, production `csp` не трогать. Это пункт проверки T1.4.
- `withGlobalTauri: false` — `window.__TAURI__` не инжектится, используется только импорт
  `@tauri-apps/api` из биндингов.
- WinMD рядом с exe: COM-активация winget требует `Microsoft.Management.Deployment.winmd`
  (Metadata-Based Marshaling) рядом с исполняемым файлом — иначе `0x80073D54` / причина
  `winmd_missing`. `apps/desktop/src-tauri/build.rs` после `tauri_build::build()` копирует
  `crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd`
  в `target/<profile>/` (рядом с `win-package-hub.exe`, для debug и release; копия перезаписывается
  только при изменении байтов, `cargo:rerun-if-changed` на исходник). Установщик T6.1 обязан
  класть тот же WinMD рядом с `win-package-hub.exe` и `win-package-hub-helper.exe`.

## 7. Переменные окружения и режимы

| Переменная | Значение | Поведение |
|---|---|---|
| `WPH_FAKE_PROVIDER` | не задана / `0` / `false` / `off` / `no` / любое другое значение | **режим по умолчанию**: реальный `WingetProvider` (id провайдера `winget`, `RuntimeMode::Winget`) |
| `WPH_FAKE_PROVIDER` | `1`, `true`, `on`, `yes` (без учёта регистра, пробелы по краям игнорируются) | `FakeProvider::demo()` с задержками (см. ниже), id провайдера `fake` (`RuntimeMode::Fake`) |
| `WPH_DATA_DIR` | путь | переопределяет каталог данных (иначе `%LOCALAPPDATA%\com.winpackagehub.desktop` — `app_local_data_dir()`) |
| `WPH_LOG` | строка фильтра tracing (напр. `info`, `debug`, `wingui_desktop_lib=trace`) | если не задана — `RUST_LOG`, иначе `info` |
| `WPH_HELPER_PATH` | путь к exe | переопределяет путь к elevated helper'у (иначе `win-package-hub-helper.exe` рядом с `win-package-hub.exe`) |

В каталоге данных runtime хранит `settings.json`, `jobs.sqlite3` (SQLite WAL) и `logs/jobs/`
(логи job'ов: `logs/jobs/<job_id>.log`). Логи приложения лежат рядом:
`logs/win-package-hub.log.YYYY-MM-DD` (daily rolling UTC, `tracing-appender`, non-blocking writer;
в debug дополнительно stdout, в release — stderr). Каталог создаётся при старте; при ошибке
создания/открытия пишется предупреждение в stderr и tracing остаётся только консольным.
Файлы `win-package-hub.log*` старше 14 дней удаляются при старте (`prune_old_app_logs`).

При старте в лог пишется `tracing::info!` с `runtime_mode = "winget" | "fake"` (или
`"no-providers"` для тестового `RuntimeMode::NoProviders`) и `data_dir`. В tracing также
логируются смена статуса провайдера, старт/финиш job'ов (`job_id`, `provider`, `action`,
`state`, `error_code`, `hresult`), изменения состояния helper'а, применение retention/prune,
shutdown и паники (panic hook: message, location, thread, backtrace при `RUST_BACKTRACE`;
предыдущий hook вызывается после записи).

Retention (`Settings.history`): при `AppService::start()` после recovery и при изменении
настроек через `update_settings` (а также вручную `AppService::prune_history_now()`)
удаляются только **терминальные** записи истории старше `retention_days` или сверх
`max_entries` и только логи удаляемых/старых терминальных job'ов (
`log_retention_days`). Активные/незавершённые job'ы и их логи не удаляются никогда; ошибки
prune логируются `tracing::warn!` и не роняют старт/сохранение настроек. `get_job_log` для
удалённого job'а возвращает `""`.

### Режим реального winget (по умолчанию)

- `bootstrap::create_service(..., RuntimeMode::Winget)` регистрирует `WingetProvider::new()`.
  Конструктор ленивый: COM/CLI не трогаются, поэтому без установленного winget приложение
  всё равно стартует.
- `AppService::start()` (вызывается из `setup` после подписки на события) запускает фоновый
  health check `ProviderRegistry::refresh_all_statuses()`. Его результат приходит событием
  `ProviderStatusChanged` и попадает в `app_snapshot()`: `ready` с версией winget, либо
  `degraded`/`unavailable` с причиной (`winmd_missing`, `app_installer_missing`,
  `com_activation_failed`, `no_usable_sources`, `version_unavailable`, `sources_unavailable`,
  `worker_unavailable`, `timeout`, ...). Фронтенд показывает `ProviderGate` с диагностикой и
  кнопкой «Повторить проверку» (`refresh_provider_status`).
- `WingetProvider` требует `Microsoft.Management.Deployment.winmd` рядом с `win-package-hub.exe`
  (см. §6); при сборке его кладёт `build.rs` (`target/debug`, `target/release`), а установщик
  T6.1 обязан положить его рядом с `win-package-hub.exe` и `win-package-hub-helper.exe`.
- `list_installed`/`list_upgrades`/`search_packages`/`get_package_details` работают через
  реальный COM/CLI. Id установленных пакетов включают ARP/MSIX-идентификаторы
  (`ARP\Machine\X64\App Name_is1`, `ARP\Machine\X64\{GUID}`, `MSIX\...`) и проходят
  валидацию `PackageRef` (пробелы внутри, `\`, `{}`, не-ASCII; запрещены пустой id,
  ведущие/завершающие пробелы, управляющие символы, длина > 256). `details` по ARP-id без
  источника ищет пакет в удалённом каталоге и возвращает `not_found` (read-only).

### Fake-режим (`WPH_FAKE_PROVIDER=1`)

Демо-каталог `Git.Git`, `Mozilla.Firefox`, `Microsoft.VisualStudioCode`, `7zip.7zip`,
`Notepad++.Notepad++`; установлены `Git.Git 2.46.0` (апгрейд до `2.47.1`), `Mozilla.Firefox
133.0` (апгрейд до `134.0`), `Microsoft.VisualStudioCode 1.96.0` (актуальная). Тайминги
Tauri-режима (`src/bootstrap.rs`): задержка старта мутации 250 мс, шаг прогресса 50 мс (итого
~0.7 с на job), коалесинг прогресса 50 мс, debounce refresh 250 мс. Юнит/интеграционные
тесты используют собственный быстрый сервис без задержек.

## 8. Реальный провайдер в desktop backend (T2.2)

- `bootstrap::RuntimeMode::{Winget, Fake, NoProviders}`; `resolve_runtime_mode`:
  `1|true|on|yes` (case-insensitive) → `Fake`, иначе → `Winget`. `NoProviders` оставлен
  только для тестов пути с пустым реестром провайдеров.
- `wingui-testkit` остаётся обычной зависимостью `wingui-desktop`: `FakeProvider` нужен в
  рантайме под `WPH_FAKE_PROVIDER=1` для разработки/демо; крейт маленький и не содержит
  Windows-кода. T6.1 может вынести его за cargo-feature, если release-сборка не должна
  содержать fake вовсе.
- Команды/события/DTO не менялись (`apps/desktop/src/bindings.ts` перегенерирован без
  изменений): `provider` передаётся строкой в запросах поиска/деталей/списков/`upgrade_all`,
  хардкода `"winget"` в UI не требуется.
- `ProviderStatusChanged` по-прежнему не несёт id провайдера (в desktop-режиме провайдер
  один — `winget` или `fake`); фронт берёт id из `app_snapshot().providers`.
