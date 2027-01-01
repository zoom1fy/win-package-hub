# Архитектура `win-package-hub`

Статус: принято как целевая архитектура (реализуется поэтапно по `docs/implementation-plan.md`).
Стек: Tauri 2, React + TypeScript + Vite, Rust (workspace).

## 1. Принципы

1. **Rust-ядро — единственный источник истины.** WebView только отображает состояние и
   отправляет намерения пользователя.
2. **Ядро не знает про UI, UI не знает про winget.** Пакетные менеджеры скрыты за
   `PackageProvider`; добавление scoop/choco — новый адаптер и запись в реестре.
3. **Основные операции winget — через COM API** `Microsoft.Management.Deployment`.
   CLI `winget.exe` — точечно: pin, export, fallback.
4. **UI никогда не работает от администратора.** Machine-scope мутации идут через
   отдельный подписанный `win-package-hub-helper.exe`, запускаемый по UAC on demand.
5. **События — снимки состояния и инвалидация**, с `seq`/`revision`; потеря события
   лечится `app_snapshot()` + resync.
6. **Никаких произвольных путей/команд из WebView.** Диалоги файлов и запуск процессов —
   только в Rust.

## 2. Процессы

```
win-package-hub.exe (medium IL, Tauri)
  WebView2 (React/TS) ◄─ invoke / "app://event" ─► Tauri host (Rust)
  AppService: очередь, кэши, stores, EventBus, ElevationBroker
  provider-winget (COM actor) для чтения и user-scope мутаций
        │ COM (out-of-proc)                        
        ▼                                           
  App Installer COM server (Microsoft.Management.Deployment)
        │
  winget.exe (pin, export, fallback)

win-package-hub-helper.exe (high IL, headless, без Tauri/WebView)
  runtime + provider-winget + named pipe server
  только install/uninstall/upgrade по фиксированному протоколу; idle-таймаут 10 мин

Storage:
  %LOCALAPPDATA%\com.winpackagehub.desktop\settings.json
  %LOCALAPPDATA%\com.winpackagehub.desktop\jobs.sqlite3
  %LOCALAPPDATA%\com.winpackagehub.desktop\logs\{win-package-hub.log.YYYY-MM-DD, jobs\<job_id>.log}
  %PROGRAMDATA%\win-package-hub\logs\{helper.log, installers\<job_id>.log}
```

Каталог данных по умолчанию — `%LOCALAPPDATA%\com.winpackagehub.desktop` (identifier Tauri);
его можно переопределить через `WPH_DATA_DIR`.

SQLite пишет только `win-package-hub.exe`. Helper не трогает пользовательскую БД: стримит
прогресс/логи клиенту, историю сохраняет клиент.

## 3. Workspace и зависимости

```
crates/
  core/           домен: модели, PackageProvider, ProviderError, OpCtx, Capabilities
  winget/         COM-привязки (WindowsPackageManager.ComInterop 1.29.380 WinMD),
                  COM-актор, CLI-runner, error_map
  runtime/        AppService, JobQueue, QueryService, SettingsStore, HistoryStore, EventBus,
                  IconService, ElevationBroker, DiagnosticsService
  helper-proto/   DTO протокола named pipe
  platform-win/   Job Objects, ShellExecuteEx runas, named pipe client/server, SID
  testkit/        FakeProvider, сценарии, фикстуры
apps/
  winget-poc/     CLI для проверки COM/CLI на реальной машине
  elevated-helper/ win-package-hub-helper.exe (requireAdministrator)
  desktop/
    src/          React + TS
    src-tauri/    команды, event pump, tray, DTO, capabilities
```

Правило зависимостей: `core` ← `winget`; `core` ← `runtime`; `runtime` не зависит от
COM- и Tauri-типов; `desktop/src-tauri` — тонкий адаптер.

## 4. Доменная модель (`core`)

- `PackageRef { provider, id, source }`, `Version(String)` (не semver). `id` — непрозрачная
  строка провайдера: каталог `Publisher.Package` или ARP/MSIX-id установленного пакета
  (внутренние пробелы, `\`, `{}`, не-ASCII допустимы; пустой id, ведущие/завершающие
  пробелы, управляющие символы и длина > 256 — нет); `provider`/`source` — строгий ASCII.
- `InstallRequest { package, version, scope, mode, install_location,
  accept_package_agreements, skip_dependencies }`.
- `InstalledPackage`, `UpgradeCandidate`, `PackageSummary`, `PackageDetails`.
- `SearchQuery`, `SearchResult { hits, truncated }`, `Capabilities`, `ProviderStatus`.
- `OpCtx { job_id, cancel, progress, log }`, `ProgressEvent`, `OpOutcome`.
- `ProviderError`: `Unavailable`, `NotFound`, `AlreadyInstalled`, `AgreementsRequired`,
  `RequiresElevation`, `BlockedByPolicy`, `NoApplicableInstaller`, `NoApplicableUpgrade`,
  `Download`, `InstallerFailed`, `Cancelled`, `Timeout`, `Unsupported`, `Protocol`.
- `PackageProvider` (async_trait, object-safe): `status`, `search`, `details`, `installed`,
  `upgrades`, `install`, `uninstall`, `upgrade`; опциональные `set_pin`, `export`,
  `import` с дефолтом `Unsupported`.

## 5. Провайдер winget

### 5.1. COM API (основной путь)

Привязки генерируются `windows-bindgen` из `Microsoft.Management.Deployment.winmd`
(NuGet `Microsoft.WindowsPackageManager.ComInterop` 1.29.380), файл привязок
коммитится. Минимальная поддерживаемая версия winget фиксируется по итогам PoC
(ориентир 1.8+); фичи новых контрактов включаются после проверки версии.

| Возможность | COM |
|---|---|
| health/version | `PackageManager.Version`, `GetPackageCatalogs` |
| sources | `PackageCatalogReference`: `ConnectAsync`, `SourceAgreements`, `RefreshPackageCatalogAsync`, `Add/RemovePackageCatalogAsync` |
| поиск/детали | `PackageCatalog.FindPackagesAsync` (`Selectors`, `Filters`, `ResultLimit`), `CatalogPackage`, `PackageVersionInfo` |
| установленные | `GetLocalPackageCatalog(InstalledPackages)` |
| обновления | `IsUpdateAvailable` / композитный каталог (последовательность подтверждается PoC) |
| install/uninstall/upgrade | `InstallPackageAsync`, `UninstallPackageAsync`, `UpgradePackageAsync` |

Известные факты из IDL:
- пагинации нет, есть `FindPackagesResult.WasLimitExceeded` → лимит 100–200 и «уточните запрос»;
- `InstallOptions`: `PackageVersionId`, `PreferredInstallLocation`, `PackageInstallScope`
  (`Any/User/System/UserOrUnknown/SystemOrUnknown`), `PackageInstallMode`
  (`Default/Silent/Interactive`), `AcceptPackageAgreements`, `SkipDependencies`,
  `LogOutputPath`, `CorrelationData`; опасные `ReplacementInstallerArguments`, `Force`,
  `AllowHashMismatch` в UI MVP не выносятся;
- `InstallProgress { State, BytesDownloaded, BytesRequired, DownloadProgress,
  InstallationProgress }`;
- `InstallResult { Status, ExtendedErrorCode, InstallerErrorCode, RebootRequired,
  CorrelationData }`; статусы `BlockedByPolicy`, `DownloadError`, `InstallError`,
  `NoApplicableInstallers`, `NoApplicableUpgrade`, `PackageAgreementsNotAccepted`, ...
- `CorrelationData` = JSON `{ job_id }`; `LogOutputPath` = файл лога установки.

### 5.2. COM-актор

Отдельный OS-поток: `CoInitializeEx(MTA)`, current-thread Tokio runtime, владеет
`PackageManager` и подключёнными каталогами. Команды из mpsc; WinRT async-операции —
через колбэк завершения → oneshot; прогресс → `OpCtx.progress`; отмена — `Cancel()` у
`IAsyncOperationWithProgress`.

Мутации — семафор 1. Чтения изначально пробуют идти параллельно с мутацией; если PoC
покажет конфликт — флаг `READS_BLOCKED_DURING_MUTATION=true` (одна линия).

### 5.3. CLI-runner

- pin (`winget pin add/remove/list/reset`) — только локально;
- export (`winget export -o file.json`);
- fallback при недоступном COM (видно в `ProviderStatus`).
- `Command::args`, stdin=null, `CREATE_NO_WINDOW`, Job Object с `KILL_ON_JOB_CLOSE`,
  вывод декодируется как UTF-8 с fallback; парсинг локализованного вывода — только
  `pin list`, изолирован и «best effort».

Import выполняется собственной очередью по распарсенному плану (install/upgrade/skip),
а не `winget import`.

### 5.4. Health check

`status()` (таймаут ~10 с): активация COM + `Version`; список источников; подключение
хотя бы одного источника; наличие CLI (отдельный флаг). Статусы: `Checking`, `Ready`,
`Degraded { reason }`, `Unavailable { reason }`.

## 6. Runtime

### 6.1. Компоненты

`ProviderRegistry`, `QueryService` (кэш installed/upgrades, single-flight refresh),
`JobQueue + JobStore`, `SettingsStore` (JSON, атомарная запись), `HistoryStore` (SQLite) +
`LogStore` (файлы), `EventBus` (`broadcast<EventEnvelope<AppEvent>>`), `ElevationBroker`,
`IconService`, `DiagnosticsService`.

### 6.2. Задачи

```rust
JobState { Queued, WaitingForElevation, Running, Cancelling, Succeeded, Failed, Cancelled,
           Interrupted { reason } }
JobSnapshot { id, batch_id, provider, action, target, title, state, progress, execution,
              revision, created_at, started_at, finished_at, error, outcome }
```

- Одна мутация на провайдера, FIFO; `RefreshSources` — тоже мутация.
- Дедупликация одинаковых активных job'ов; конфликт операций над одним пакетом → `Conflict`.
- `UpgradeAll` — батч: свежий список обновлений → `batch_id` → N job'ов `Upgrade`;
  `mode`/`accept_package_agreements`/`skip_dependencies` берутся из `Settings.install` на
  момент submit, `scope` — из `UpgradeCandidate.scope` (`User`/`Machine`/`Unknown → Any`),
  `version` — `Some(available_version)`; отмена батча отменяет ожидающие и текущий; по
  умолчанию продолжаем после ошибки, в конце сводка.
- Отмена: `Queued → Cancelled`; `Running → Cancelling`, терминальный исход определяет
  провайдер (`Succeeded` или `Cancelled`).
- Ретрай — новый job из `request_json`, только для retryable-ошибок; `RequiresElevation`
  не ретраится автоматически, UI предлагает «Повторить от имени администратора».
- `revision` растёт на каждом изменении; события несут полный snapshot; фронт применяет
  только более новую ревизию.
- Маршрутизация T4.2: `install`/`uninstall`/`upgrade` со `scope = Machine` получают
  `execution = Elevated` и идут через `ElevationBroker` (не через локальный провайдер);
  `User`/`Any` — `Local`. Elevated job: `Queued → WaitingForElevation` (запуск helper/UAC,
  подключение, handshake, ожидание `Accepted`) `→ Running` (по `Accepted`) `→ Succeeded /
  Failed / Cancelled`; отмена в `WaitingForElevation` переводит в `Cancelling` и отменяет
  запуск/подключение (поздний helper завершается). Обрыв соединения с helper'ом во время
  job'а → `Interrupted { HelperLost }` + refresh installed/upgrades (установка могла частично
  пройти). Один helper на серию job'ов (соединение переиспользуется после успеха/отмены/
  терминальной ошибки helper'а); `Ping` каждые 10 с во время job'а; после `HelperLost`,
  `busy`, protocol/timeout или `helper_stop`/`helper_restart` следующий elevated job
  запускает helper заново (UAC). Ошибки запуска/handshake → `helper_uac_declined`,
  `helper_not_found`, `helper_connect_timeout`, `helper_version_mismatch`,
  `helper_protocol_error`, ...; терминальные ошибки helper'а сохраняют свои коды/детали.
  `AppSnapshot` содержит `helper_state` (`inactive | starting | active | unavailable`),
  его изменения эмитятся как `HelperStateChanged`; команды `helper_stop`/`helper_restart`
  возвращают `HelperStateDto` (`conflict`, пока elevated job активен).

### 6.3. События

```rust
EventEnvelope { seq, event }
AppEvent { JobUpdated(JobSnapshot), BatchUpdated(BatchSnapshot), DataChanged { scope },
           ProviderStatusChanged(ProviderStatus), HelperStateChanged(HelperState),
           SettingsChanged(Settings), Toast(Toast), ResyncRequired }
```

Прогресс коалесится до ~10 Гц на job. Логи не идут через события: пишутся в файл, UI
опрашивает `get_job_log` при открытой панели (~250 мс). При `RecvError::Lagged` pump
эмитит `ResyncRequired` → фронт делает `app_snapshot()` + инвалидацию.
`DataChanged(History)` эмитится после создания/обновления записей истории в SQLite
(submit — по одному на job/батч, терминальный статус, shutdown, recovery при старте) и
никогда — при отклонённых запросах, ошибках записи или `ResyncRequired`; runtime историю
в ответ не перезапрашивает. `HelperStateChanged` эмитится на каждом изменении
`helper_state` (`Starting`, `Active`, `Unavailable`, `Inactive`), `helper_state` входит в
`AppSnapshot`.

### 6.4. Запросы и кэш

`installed`/`upgrades` кэшируются; refresh: старт, завершение успешной мутации
(debounce 500 мс), изменение источников, ручная кнопка, фокус окна при устаревании
> 10 мин. После refresh — `DataChanged`. UI не «додумывает» установленное состояние.

## 7. Повышение прав

| Операция | Где выполняется |
|---|---|
| чтение (search/details/installed/upgrades) | `win-package-hub.exe` |
| install/uninstall/upgrade, scope=User | `win-package-hub.exe` |
| install/uninstall/upgrade, scope=Machine | helper (UAC) |
| scope=Any/Default и Unknown | локально; при `RequiresElevation` — ошибка с действием «Повторить от имени администратора» (новый job через helper) |
| pin, export, import, sources, refresh sources | `win-package-hub.exe` |

Запуск: pipe name + 256-битный nonce → `ShellExecuteExW` verb `runas` →
handshake `Hello/HelloAck { protocol, app_version, nonce, helper_version, winget_version }`
→ `Accepted/Progress/LogChunk/Finished`, Ping каждые 10 с, idle 10 мин.

Протокол: length-prefixed JSON (u32 + JSON, кадр ≤ 1 МиБ). Методы helper'а: `Install`,
`Uninstall`, `Upgrade`, `Cancel`, `Ping`, `Shutdown`. Никаких произвольных команд,
путей и аргументов.

Безопасность: helper в `%ProgramFiles%\win-package-hub\`, подписан, манифест
`requireAdministrator`; pipe DACL для текущего пользователя/администраторов;
`ImpersonateNamedPipeClient` + проверка SID/подписанного PID `win-package-hub.exe`; nonce обязателен.
Реализация T4.2: брокер в `wingui-runtime` (`elevation/`) определяет `HelperState` и
`HelperTransport` (production — `PipeHelperTransport` поверх `platform-win`: путь
`WPH_HELPER_PATH` или `win-package-hub-helper.exe` рядом с exe, pipe `win-package-hub-helper-<pid>-<hex>`,
nonce, `--client-sid`, `launch_elevated` в `spawn_blocking`, подключение с дедлайном);
handshake проверяет protocol и точное совпадение версии; отмена во время запуска
терминирует поздно подключившийся helper; `AppService::shutdown` после остановки очереди
шлёт `Shutdown`/terminate helper'у. В тестах транспорт подменяется фейком (без UAC).

При UAC с другим администратором SID отличается — клиент всегда передаёт `PackageRef`
с явным `source`. Детали проверяются в PoC.

Отказы: UAC declined → `Failed(helper.uac_declined)`; потеря helper'а →
`Interrupted { HelperLost }` (установщик мог продолжиться — баннер «проверьте
установленные пакеты»); рестарт приложения → `Interrupted { AppRestart }`, авто-ретрай
мутаций запрещён; обновление приложения — только при пустой очереди и остановленном helper.

## 8. Tauri-слой

- `DesktopState { svc: Arc<AppService> }`; команды тонкие, возвращают DTO из `ipc.rs`.
- Команды: `app_snapshot`, `ui_ready`, settings/diagnostics/helper; провайдеры
  (status, sources, pin, export/import, refresh); каталог (search, details, installed,
  upgrades, icon); задачи (submit, cancel, cancel_batch, retry, list, history, log).
- `ApiError { code, message, retryable, details }`; фронт переводит `code` в текст/действия.
- Диалоги файлов — в Rust; путь не пересекает IPC.
- Старт: tracing/panic hook → single-instance → dirs/settings/БД/миграции → runtime →
  event pump → скрытое окно → фронт подписывается на `app://event`, затем `app_snapshot`
  (события с `seq <= snap.seq` игнорируются) → `ui_ready` показывает окно; health check
  фоном.
- Tray, уведомления, подтверждение выхода при активных job'ах, `Shutdown` helper'у.
- Capabilities: `core:default`, dialog, notification, opener (http/https allowlist),
  updater, window-state. Без shell/fs для фронта. Жёсткий CSP, без удалённых скриптов;
  внешние ссылки — opener; метаданные — только как текст; иконки — HTTPS, лимит размера,
  растровые, кэш на диске, SVG не рендерим.

## 9. Фронтенд

React + TS + Vite; TanStack Query v5, Zustand, React Router (hash), Tailwind + shadcn/ui
(Radix), `@tanstack/react-virtual`, i18next (ru/en), zod; типы из `tauri-specta`/`ts-rs`.

- Server state — TanStack Query; свежесть через `DataChanged`-инвалидацию.
- Jobs — Zustand store (`byId`, `order`, `batches`, `lastSeq`), применение по `revision`.
- UI state — Zustand + localStorage.
- Экраны: Onboarding/Diagnostics; Discover (master-detail, debounce, лимит, `truncated`);
  Installed; Updates (батч); Activity (очередь, батчи, история, лог-вьюер); Sources;
  Settings.
- Кнопка установки смотрит в jobs-store (активный job блокирует повторную отправку).
- Ошибки: `code → i18n + действия` («Повторить», «Повторить от имени администратора»,
  «Открыть лог»).

## 10. Хранение

- `settings.json` с `schema_version`, атомарная запись, бэкап, валидация; настройки winget
  напрямую не редактируются.
- SQLite (`rusqlite` bundled, WAL, один writer): `jobs` (id, batch_id, provider, action,
  package_id, source, title, request_json, state, execution, версии, scope, error_code,
  error_message, hresult, installer_exit_code, reboot_required, timestamps, log_path),
  индексы по created_at/batch_id/state; опционально `package_meta`.
- Миграции по `PRAGMA user_version`, бэкап перед миграцией. Логи job'ов — файлы;
  retention чистит и БД, и логи.
- При старте незавершённые job'ы → `Interrupted`.

## 11. Ключевые сценарии

- **Старт**: окно скрыто → setup → подписка → snapshot → `ui_ready` → показ; health check
  фоном; installed/upgrades лениво.
- **Поиск**: debounce → `search_packages` с токеном → COM `FindPackagesAsync`; бейджи
  установки — из кэша installed; `WasLimitExceeded` → «уточните запрос».
- **Установка user**: submit → Queued → Running (COM actor) → progress → Succeeded →
  `DataChanged` → refresh. `RequiresElevation` → Failed + действие admin-retry.
- **Установка machine**: WaitingForElevation → broker → UAC → handshake → Running →
  pipe → Finished → история + refresh.
- **UpgradeAll**: свежий upgrades → batch_id → последовательные Upgrade job'ы →
  BatchUpdated/JobUpdated → сводка + тост.
- **Import**: нативный диалог в Rust → parse → `ImportPlan` → preview → `apply_import` →
  job'ы в общую очередь.
- **Выход/обновление**: подтверждение при активных job'ах; updater только при пустой
  очереди и остановленном helper'е.

## 12. Надёжность/производительность/безопасность

Первый кадр ≤ 1.5 с; health/списки фоном; события ≤ 10 Гц; логи polling; иконки лениво
(≤ 6 загрузок). Отдельные коды ошибок для отсутствия App Installer, старой версии, политик,
сети, msstore, соглашений. `1618` (занят Windows Installer) — retryable. `reboot_required` —
флаг/баннер, без авто-перезагрузки. tracing с `job_id/provider/action/hresult`; сырой
installer-лог — в файл; телеметрии по умолчанию нет.

## 13. Тестирование и релиз

- `core` — юнит-тесты; `runtime` — с `FakeProvider` (очередь, отмена, батчи, ретраи,
  рестарт, события/resync); `winget` — error map, прогресс, аргументы, фикстуры pin;
  read-only контрактные тесты под env-флагом, мутации — только в VM/по явному разрешению.
- Frontend — Vitest + Testing Library + `@tauri-apps/api/mocks`; E2E smoke через
  `tauri-driver` (по возможности).
- CI: fmt, clippy `-D warnings`, `cargo test --workspace`, npm typecheck/lint/test/build,
  `tauri build` NSIS.
- Установка per-machine в `%ProgramFiles%\win-package-hub\`, Authenticode-подпись exe/установщика,
  `tauri-plugin-updater` с подписанным манифестом; WebView2 bootstrapper.
- Рядом с `win-package-hub.exe` и `win-package-hub-helper.exe` установщик кладёт
  `Microsoft.Management.Deployment.winmd` (COM Metadata-Based Marshaling для winget; без него
  активация падает с `0x80073D54` / `winmd_missing`). В дереве сборки его копирует
  `apps/desktop/src-tauri/build.rs` (и `apps/winget-poc/build.rs`) в `target/<profile>/`.
- Helper protocol/app version проверяются в handshake.

## 14. Открытые вопросы (закрываются PoC)

1. Генерация и работа COM-привязок из WinMD 1.29.380 (прогресс, `Cancel()`).
2. Точная последовательность вызовов для `upgrades` (local/composite, `IsUpdateAvailable`).
3. Конкурентность `FindPackagesAsync` во время `InstallPackageAsync`.
4. Helper при standard user + UAC с другим администратором (DACL, SID, источники).
5. `LogOutputPath` для разных типов инсталляторов.
6. Формат `winget export` и стабильность парсинга `pin list`.
