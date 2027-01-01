# План реализации `win-package-hub`

> Приложение переименовано в `win-package-hub`; внутренние имена Rust-крейтов сохранены
> исторически (`wingui-*`). Исторические записи ниже могут упоминать прежнее имя репозитория
> и бинарников (`wingui.exe`); актуальные пользовательские имена — `win-package-hub.exe`,
> `win-package-hub-helper.exe`, env `WPH_*`.

Основа: `docs/architecture.md`. Репозиторий: `C:\Users\Ivan\Desktop\wingui`.
Дата старта: 2026-12-31.

## Как читать и выполнять

Легенда статусов: `[ ]` — не начато, `[~]` — в работе, `[x]` — сделано и проверено
оркестратором, `[!]` — заблокировано/manual-проверка.

Правила процесса:

1. Один пункт плана = один субагент (`general`) = отдельная проверка оркестратором.
2. Перед стартом пункта оркестратор фиксирует статус `[~]`; после возврата субагента
   смотрит `git status`/`git diff`, запускает проверки из блока «Проверка» и только потом
   ставит `[x]` и делает коммит.
3. Зависимые пункты идут последовательно. Параллельно можно запускать только пункты,
   которые не редактируют общие файлы.
4. Субагент не меняет статусы в этом файле и не коммитит; отчёт — по формату из `AGENTS.md`.
5. Пункты с UAC-диалогом помечаются как manual: код и тесты без elevation делаются
   автоматически, реальный UAC-смоук выполняется пользователем/вручную.
6. Definition of Done для кодового пункта: `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`
   (плюс фронтенд-проверки для UI-пунктов), нет заглушек/TODO в реализованном объёме,
   документация обновлена.

Команды проверки (из корня репозитория):

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# фронтенд (apps/desktop):
npm run typecheck; npm run lint; npm run test -- --run; npm run build
```

---

## Фаза 0. Подготовка и PoC (снятие технологических рисков)

### T0.1. Bootstrap репозитория и документации — `[x]` (оркестратор, предусловие)
- **Сделано:** git-репозиторий, `AGENTS.md`, `.gitignore`, `rustfmt.toml`,
  `rust-toolchain.toml`, корневой `Cargo.toml` (workspace + placeholder-крейты),
  `docs/architecture.md`, этот план.
- **Проверка:** `cargo check --workspace` — зелёный до реализации.

### T0.2. Winget COM: привязки и read-only PoC — `[x]`
- **Зависимости:** T0.1.
- **Задача:** скачать/зафиксировать `Microsoft.Management.Deployment.winmd` из NuGet
  `Microsoft.WindowsPackageManager.ComInterop 1.29.380` (или проверенный эквивалент),
  сгенерировать `windows-bindgen` привязки в `crates/winget/src/com/bindings.rs`
  (не редактировать руками, зафиксировать источник в шапке), реализовать минимальный
  COM-доступ и CLI `apps/winget-poc` с подкомандами: `version`, `sources`, `search <q>`,
  `installed` (с `--limit`), `upgrades` (если получится подтвердить способ).
  Зафиксировать в `docs/poc-winget.md`: версия winget, использованные CLSID/IID, какие
  методы работают, `WasLimitExceeded`, время ответов, найденные статусы/ошибки.
- **Файлы:** `crates/winget/**`, `apps/winget-poc/**`, `docs/poc-winget.md`,
  при необходимости временный скрипт генерации в `scripts/`.
- **Проверка:** `cargo run -p winget-poc -- version`, `sources`, `search git`,
  `installed --limit 10`; `cargo test -p wingui-winget`; clippy/fmt.
- **Выход:** рабочий read-only доступ к winget через COM без CLI-парсинга.

### T0.3. Winget COM: мутации, прогресс, отмена, конкурентность — `[x]`
- **Зависимости:** T0.2.
- **Задача:** в PoC/провайдере реализовать `InstallPackageAsync`/`UninstallPackageAsync`/
  `UpgradePackageAsync` с прогрессом (`InstallProgress`), `Cancel()`, маппингом
  `InstallResultStatus`, `RebootRequired`, `CorrelationData`, `LogOutputPath`.
  Проверить на безопасном маленьком пакете (установить user-scope, затем удалить,
  состояние машины восстановить). Проверить, можно ли выполнять `FindPackagesAsync`
  во время `InstallPackageAsync`; зафиксировать вывод. Проверить остановку установки по
  отмене на фазе загрузки.
- **Файлы:** `crates/winget/**`, `apps/winget-poc/**`, `docs/poc-winget.md`.
- **Проверка:** `cargo run -p winget-poc -- install <pkg>`, `uninstall <pkg>`,
  тесты error map; отчёт с фактическими кодами/выводом и подтверждением, что тестовый
  пакет удалён.
- **Выход:** подтверждённая стратегия мутаций и конкурентности для провайдера.

### T0.4. Spike протокола helper'а (без UAC) — `[x]`
- **Зависимости:** T0.1.
- **Задача:** спроектировать `helper-proto` (ClientMsg/ServerMsg, фрейминг u32+JSON,
  лимит 1 МиБ, handshake с protocol/app_version/nonce), реализовать базовый named pipe
  server/client в `platform-win` и интеграционный тест «клиент ↔ сервер» в одном
  процессе/без elevation (для запуска elevated-версии нужен UAC — manual). Проверить
  `ShellExecuteExW runas` обёртку компиляцией и unit-тестом аргументов; реальный запуск
  `win-package-hub-helper.exe` пометить manual.
- **Файлы:** `crates/helper-proto/**`, `crates/platform-win/**`, `apps/elevated-helper/**`
  (минимальный сервер), `docs/poc-helper.md`.
- **Проверка:** `cargo test -p wingui-helper-proto -p wingui-platform-win`,
  `cargo build -p wingui-helper`; manual-шаг описан в отчёте.

---

## Фаза 1. Каркас приложения (FakeProvider)

### T1.1. Крейт `core` — `[x]`
- **Зависимости:** T0.1.
- **Задача:** реализовать доменные типы из `architecture.md` §4: `ProviderId`,
  `PackageRef`, `Version`, `InstallScope`, `InstallMode`, `InstallRequest`,
  `UninstallRequest`, `UpgradeRequest`, `PinPolicy`, `PackageSummary`, `PackageDetails`,
  `InstalledPackage`, `UpgradeCandidate`, `SearchQuery`, `SearchResult`,
  `Capabilities`, `ProviderStatus`/`ProviderInfo`, `OpCtx`, `ProgressEvent`, `Phase`,
  `LogSink` (trait/абстракция), `OpOutcome`, `ProviderError`, `PackageProvider`.
  Валидация `PackageRef`/запросов (непустой id, допустимые символы, лимиты).
  Юнит-тесты сериализации, валидации, дефолтных `Unsupported`-методов трейта.
- **Файлы:** `crates/core/**`.
- **Проверка:** `cargo test -p wingui-core`, clippy/fmt.
- **Выход:** стабильный контракт, от которого зависят runtime и winget.

### T1.2. Runtime: очередь, события, настройки, история + `testkit` — `[x]`
- **Зависимости:** T1.1.
- **Задача:** реализовать `runtime`: `ProviderRegistry`, `EventBus` (`EventEnvelope`,
  `AppEvent`, `seq`), `JobQueue` (FIFO, одна мутация, состояния job'а, `revision`,
  дедупликация, конфликты, отмена, `Interrupted`, `UpgradeAll` батчем, ретрай),
  `QueryService` (кэш installed/upgrades, single-flight, `DataChanged`), `SettingsStore`
  (JSON, атомарная запись, валидация), `HistoryStore` (SQLite `rusqlite` bundled, WAL,
  миграции `user_version`, jobs, рестарт-маркировка), `LogStore` (файлы job-логов),
  `AppService` с фасадом для UI, `AppSnapshot`.
  `testkit`: `FakeProvider` со сценариями (задержки, прогресс, ошибки, зависание,
  отмена, вызов-лог). Тесты: порядок/дедуп/конфликт/отмена/батч/рестарт/refresh/
  события-resync/настройки (атомарность, битый JSON)/SQLite-миграции.
- **Файлы:** `crates/runtime/**`, `crates/testkit/**`.
- **Проверка:** `cargo test -p wingui-runtime -p wingui-testkit`, clippy/fmt.
- **Выход:** ядро работает с FakeProvider без Tauri и winget.

### T1.3. Tauri backend shell + IPC — `[x]`
- **Зависимости:** T1.2.
- **Задача:** превратить `apps/desktop/src-tauri` в Tauri 2 приложение (библиотека
  `wingui_lib` + `main.rs`), подключить `runtime` через `DesktopState`, DTO и `ApiError`
  в `ipc.rs`, команды: `app_snapshot`, `ui_ready`, `get_settings`, `update_settings`,
  каталог/задачи (минимум для FakeProvider: `search_packages`, `get_package_details`,
  `list_installed`, `list_upgrades`, `submit_job`, `cancel_job`, `cancel_batch`,
  `retry_job`, `list_jobs`, `list_history`, `get_job_log`), event pump
  `broadcast → app.emit("app://event")` с `ResyncRequired` при лаге. Feature/env
  `WPH_FAKE_PROVIDER=1` (или cargo feature) включает FakeProvider с демо-данными и
  искусственными задержками. Настроить capabilities/CSP, скрытое окно до `ui_ready`.
  Rust-тесты DTO/ошибок/команд (без запуска окна).
- **Файлы:** `apps/desktop/src-tauri/**` (кроме фронтенда), при необходимости
  `crates/testkit/**`.
- **Проверка:** `cargo check -p wingui-desktop`, `cargo test -p wingui-desktop`,
  clippy/fmt; `tauri build`/`cargo tauri dev` smoke — насколько возможно без GUI-сессии.
- **Выход:** backend отвечает на команды и шлёт события.

### T1.4. Frontend shell (React/TS) — `[x]`
- **Зависимости:** T1.3 (контракт команд/событий).
- **Задача:** `apps/desktop` frontend: Vite + React + TS, роутинг (Discover, Installed,
  Updates, Activity, Sources, Settings), сгенерированные/типизированные DTO, `lib/ipc.ts`,
  подписка на `app://event` с seq-фильтром и обработкой `ResyncRequired`, Zustand
  `jobs` store (по `revision`) и `ui` store, TanStack Query + маппинг `DataChanged` →
  инвалидация, базовые layout/sidebar/topbar, страницы-каркасы с реальными запросами
  к FakeProvider (списки, поиск, карточка job'а, прогресс, кнопки submit/cancel),
  локализация ru (базовая), error boundary, `ui_ready`. Стили Tailwind (можно
  минимальные собственные компоненты без тяжёлой библиотеки).
- **Файлы:** `apps/desktop/src/**`, `apps/desktop/package.json`, конфиги Vite/TS,
  `apps/desktop/index.html`.
- **Проверка:** `npm install`, `npm run typecheck`, `npm run lint`, `npm run test -- --run`,
  `npm run build`.
- **Выход:** UI работает с FakeProvider: поиск, списки, постановка/отмена/история задач.

### T1.5. Интеграционный smoke каркаса — `[x]` (оркестратор)
- **Зависимости:** T1.3, T1.4.
- **Задача:** собрать Tauri-приложение с FakeProvider, запустить (если доступна
  GUI-сессия) и проверить окно/команды; прогнать все проверки workspace; исправить
  найденные интеграционные дефекты; обновить документацию.

---

## Фаза 2. Winget: чтение и онбординг

### T2.1. `winget` provider (read side) — `[x]`
- **Зависимости:** T1.1, T0.2.
- **Задача:** на базе PoC реализовать `WingetProvider`: COM-актор (MTA-поток, очередь
  команд, таймауты), `status()` (версия, источники, health, минимальная версия),
  `search`, `details`, `installed`, `upgrades`, `sources` (list, connect/agreements,
  refresh), маппинг ошибок, нормализацию прогресса, `Capabilities`. Провайдер реализует
  `PackageProvider`; мутации пока возвращают `Unsupported`/заглушку до T3.1.
  Контрактные read-only тесты под env `WPH_TEST_WINGET=1` (игнорируются по умолчанию).
- **Файлы:** `crates/winget/**`.
- **Проверка:** unit-тесты; gated-тесты с реальным winget; `cargo run -p winget-poc`.
- **Выход:** провайдер готов для runtime.

### T2.2. Runtime: реальный провайдер, кэши, онбординг — `[x]`
- **Зависимости:** T1.2, T2.1.
- **Задача:** `ProviderRegistry`: winget включается по умолчанию, FakeProvider — по
  флагу. Асинхронный health check после старта, `ProviderStatusChanged`, `QueryService`
  с реальным провайдером, `DataChanged` после refresh, `refresh_provider_status`,
  `refresh_sources` (как job или команда — согласовать с планом), источники
  (list/add/remove/update), согласия источников. Интеграционные тесты с FakeProvider;
  ошибки недоступного winget → статус/онбординг DTO.
- **Файлы:** `crates/runtime/**`, `apps/desktop/src-tauri/**` (команды статуса/источников).
- **Проверка:** `cargo test -p wingui-runtime -p wingui-desktop`.
- **Выход:** runtime отдаёт реальные данные winget и статус провайдера.

### T2.3. Frontend: Discover / Installed / Updates на реальных данных — `[x]`
- **Зависимости:** T1.4, T2.2.
- **Задача:** подключить реальные команды; экран Discover (debounce 250–300 мс, отмена
  предыдущего поиска, `truncated` → «уточните запрос», фильтр источника, master-detail,
  детали, бейджи «Установлено»/«Есть обновление» из кэша installed/upgrades); Installed
  (фильтры, поиск, обновить); Updates (список, выбор, кнопка «Обновить всё» пока
  неактивна/готовит запрос); экран онбординга/диагностики статуса winget; состояния
  загрузки/пусто/ошибка; иконки-заглушки (монограмма).
- **Файлы:** `apps/desktop/src/**`.
- **Проверка:** typecheck/lint/test/build; ручной/автоматический smoke с FakeProvider и,
  если возможно, с реальным winget.
- **Выход:** оболочка пригодна для просмотра реального каталога.

### T2.4. UI-тесты и доступность чтения — `[ ]`
- **Зависимости:** T2.3.
- **Задача:** компонентные тесты (Vitest + Testing Library + mockIPC) для поиска,
  бейджей, онбординга, error mapping; клавиатурная навигация, aria-атрибуты ключевых
  элементов, пустые/ошибочные состояния; скелетоны; виртуализация списков.
- **Файлы:** `apps/desktop/src/**`.
- **Проверка:** `npm run test -- --run`, typecheck/lint/build.

---

## Фаза 3. Мутации, очередь, история

### T3.1. `winget` provider: мутации, прогресс, отмена, CLI pin/export — `[x]`
- **Зависимости:** T0.3, T2.1.
- **Задача:** реализовать `install`/`uninstall`/`upgrade` через COM-актор по контракту
  `PackageProvider` (InstallOptions, CorrelationData, LogOutputPath, progress, cancel,
  outcome/RebootRequired, error mapping). Реализовать CLI-runner: pin (add/remove/list/
  reset, изолированный best-effort парсер), export (`winget export` → JSON в temp),
  fallback-флаги. `LogSink`: локальный файл + потоковые колбэки. Gated-тесты мутаций в
  VM/по разрешению.
- **Файлы:** `crates/winget/**`.
- **Проверка:** unit-тесты; `cargo run -p winget-poc -- install/uninstall` (с разрешения);
  clippy/fmt.
- **Выход:** полный `PackageProvider` для winget.

### T3.2. Runtime: исполнение мутаций, refresh, батчи, retry — `[x]`
- **Зависимости:** T1.2, T3.1.
- **Задача:** подключить реальный провайдер к `JobQueue`: выбор local-исполнения,
  прогресс → snapshot (≤10 Гц), лог-файлы, `DataChanged` после мутаций с debounce,
  refresh installed/upgrades, `UpgradeAll` батч, `refresh_sources` job, `retry_job`,
  `cancel_batch`, `RequiresElevation` → действие admin-retry, `Interrupted` при рестарте.
  Тесты на FakeProvider + интеграция с реальным (gated/read).
- **Файлы:** `crates/runtime/**`.
- **Проверка:** `cargo test -p wingui-runtime`.
- **Выход:** вся логика задач в runtime.

### T3.3. Frontend: установка, Activity, история, лог-вьюер — `[x]`
- **Зависимости:** T1.4, T3.2.
- **Задача:** диалог/поповер установки (версия, scope, silent/interactive, папка,
  согласия), кнопка установки по состоянию job'ов, экран Activity (очередь, карточки
  батчей, отмена, ретрай, действия по кодам ошибок), история с пагинацией, лог-вьюер
  (tail-polling ~250 мс), тосты завершения, обновление списков после `DataChanged`,
  блокировка дублей.
- **Файлы:** `apps/desktop/src/**`.
- **Проверка:** typecheck/lint/test/build; smoke с FakeProvider.
- **Выход:** пользователь может ставить/удалять/обновлять пакеты из UI.

### T3.4. Smoke мутаций на реальной машине — `[x]` (выполнен после T3.4a)
- **Зависимости:** T3.1–T3.3.
- **Задача:** прогнать user-scope install → cancel (на загрузке) → install → uninstall
  для безопасного тестового пакета, проверить события/историю/refresh; убедиться, что
  пакет удалён; зафиксировать в `docs/poc-winget.md`.
- **Статус:** первый прогон выполнен (`docs/smoke-t3.4.md`): отмена, установка и удаление
  через UI работают, пакет удалён; выявлен backend-дефект — устаревший `installed`/`upgrades`
  в долгоживущей COM-сессии после мутаций (см. T3.4a). T3.4 закрывается после T3.4a и
  повторной проверки автообновления UI без перезапуска.

### T3.4a. Fix: свежий `installed`/`upgrades` после мутаций в одной COM-сессии — `[x]`
- **Зависимости:** T3.4 (найденный дефект).
- **Задача:** устранить устаревший список установленных/обновлений в долгоживущей
  COM-сессии `WingetProvider`/`WingetClient` после install/uninstall/upgrade (кэш
  композитного/локального каталога): сбрасывать/пересоздавать читающую COM-сессию
  (`ComSession`/`PackageManager`) после завершения мутации (в т.ч. при ошибке/отмене,
  если возможны частичные изменения). Покрыть gated live-тестом провайдера (install →
  `installed()` в том же provider содержит пакет; uninstall → не содержит) и повторить
  реальный UI-smoke без перезапуска приложения (автообновление Installed/Discover после
  `DataChanged`). Машина должна быть очищена.
- **Файлы:** `crates/winget/**`, `docs/smoke-t3.4.md` (addendum), при необходимости
  `crates/runtime/**`/frontend (если всплывёт ещё дефект).
- **Проверка:** `cargo test -p wingui-winget`, gated live-тест, `cargo test --workspace`,
  clippy/fmt; UI smoke с `BurntSushi.ripgrep.MSVC` (установка → список обновился без
  перезапуска → удаление → список обновился без перезапуска → очистка).

---

## Фаза 4. Повышение прав (helper)

### T4.1. `platform-win` + `elevated-helper` — `[x]`
- **Зависимости:** T0.4.
- **Задача:** named pipe server/client (токеновая модель, DACL, impersonation/SID,
  проверка PID/подписи по возможности), `ShellExecuteExW runas` запуск, Job Object
  обёртка, `win-package-hub-helper.exe`: манифест `requireAdministrator`, pipe server с handshake
  (protocol/app_version/nonce), обработка `Install/Uninstall/Upgrade/Cancel/Ping/Shutdown`
  через `WingetProvider`, idle-таймаут, heartbeat, логи в ProgramData, ограничение размера
  кадра. Unit/integration тесты без elevation (in-process pipe/транспорт).
- **Файлы:** `crates/platform-win/**`, `crates/helper-proto/**`,
  `apps/elevated-helper/**`.
- **Проверка:** `cargo test -p wingui-platform-win -p wingui-helper-proto`,
  `cargo build -p wingui-helper`, clippy/fmt.
- **Выход:** helper собирается и готов к UAC-запуску.

### T4.2. Runtime: ElevationBroker и маршрутизация machine-операций — `[x]`
- **Зависимости:** T3.2, T4.1.
- **Задача:** `ElevationBroker` (запуск helper, подключение, handshake, heartbeat,
  idle shutdown, повтор при падении), выбор lane по scope (таблица `architecture.md` §7),
  проксирование прогресса/логов/отмены, `WaitingForElevation`, `HelperStateChanged`,
  `helper_restart/helper_stop`, `Interrupted { HelperLost }`, версия-несовпадение.
  Тесты с фейковым транспортом (без UAC): success, cancel, helper lost, uac declined,
  version mismatch, dedupe.
- **Файлы:** `crates/runtime/**`, `apps/desktop/src-tauri/**` (команды helper).
- **Проверка:** `cargo test -p wingui-runtime -p wingui-desktop`.
- **Выход:** machine-операции уходят в helper, UI получает состояния.

### T4.3. Frontend: helper-состояния и админ-ретрай — `[x]`
- **Зависимости:** T4.2.
- **Задача:** индикатор helper'а, статусы `WaitingForElevation` (UAC), действия
  «Повторить от имени администратора», баннеры `helper.uac_declined`, `helper.lost`,
  `Interrupted` после рестарта, «проверьте установленные пакеты», кнопки
  helper_restart/helper_stop в настройках/диагностике.
- **Файлы:** `apps/desktop/src/**`.
- **Проверка:** typecheck/lint/test/build с mockIPC.

### T4.4. Ручной UAC-смоук — `[!]` (manual, требует участия пользователя)
- **Зависимости:** T4.1–T4.3.
- **Задача:** установить/запустить сборку, нажать machine-install, подтвердить/отклонить
  UAC, проверить handshake, прогресс, отмену, закрытие helper'а; проверить standard-user
  сценарий. Результаты — в `docs/poc-helper.md`.

---

## Фаза 5. Полнота функциональности

### T5.1. Источники и соглашения: API + UI — `[ ]`
- **Зависимости:** T2.2, T3.3.
- **Задача:** команды источников (list/add/remove/update/refresh) на реальном COM,
  согласия источников (SourceAgreements, Accept/SaveAccepted), UI Sources (список,
  соглашения, добавление/удаление/обновление, предупреждения per-user/helper), ошибки
  политики/сети. Тесты с FakeProvider; реальные — gated.

### T5.2. Pin, export, import — `[ ]`
- **Зависимости:** T3.1–T3.3.
- **Задача:** runtime-сервисы pin/export/import: нативные диалоги в Rust, экспорт
  `winget export` (или собственный совместимый формат), парсер импорта, `ImportPlan`
  (новые/обновления/уже установлены/недоступны), preview + `apply_import` батчем через
  очередь, pin-операции и best-effort отображение, UI в Installed/Settings. Тесты
  парсера/плана с фикстурами.

### T5.3. Tray, single instance, уведомления, выход — `[x]`
- **Зависимости:** T1.3, T3.3.
- **Задача:** tray-иконка и меню, single-instance, close-to-tray, уведомления о
  завершении батча/ошибке при неактивном окне, подтверждение выхода при активных job'ах,
  корректное завершение (отмена, Interrupted, flush, shutdown helper'а), настройки
  поведения окна.

### T5.4. Settings, диагностика, i18n, темы, updater — `[ ]`
- **Зависимости:** T3.3.
- **Задача:** полный экран настроек (установка по умолчанию, уведомления, трей, тема,
  язык ru/en, история/логи, провайдеры, обновления), экспорт диагностики (нативный
  диалог, версии, статусы, последние ошибки), i18n ru/en, светлая/тёмная/системная тема,
  `tauri-plugin-updater` (подписанный манифест, отложенное применение при активных
  job'ах/helper'е) с конфигом-заглушкой для ключей.

### T5.5. Логи, panic hook, retention — `[x]`
- **Зависимости:** T3.2.
- **Задача:** tracing с полями job_id/provider/action/hresult, rolling-логи, panic hook
  (в т.ч. helper), retention/очистка истории и логов, ротация, `report_frontend_error`,
  маскирование чувствительного.

---

## Фаза 6. Стабилизация и релиз

### T6.1. Сборка установщика и брендинг — `[ ]`
- **Зависимости:** T5.
- **Задача:** иконки/логотипы, `tauri.conf.json` (identifier, NSIS per-machine,
  WebView2 bootstrapper, updater endpoint/pubkey placeholders), манифест helper'а в
  сборке, build-скрипт/документация подписи (Authenticode + minisign), проверка
  `cargo tauri build` (NSIS) и состава установки; без реальных сертификатов.

### T6.2. QA-матрица, E2E, производительность, доступность — `[ ]`
- **Зависимости:** T5.
- **Задача:** сценарии ручной проверки в `docs/qa-matrix.md` (Win10/11, ru/en, admin/
  standard, UAC accept/deny, offline, msstore, отмена, рестарт, обновление приложения),
  E2E smoke (если возможно через tauri-driver/Playwright), перф-бюджеты (старт, поиск,
  события), аудит доступности, проверка CSP/capabilities, `cargo deny`.

### T6.3. Релизная документация и CI — `[ ]`
- **Зависимости:** T6.1, T6.2.
- **Задача:** финализировать `README.md` (возможности, сборка, запуск, ограничения),
  `.github/workflows/ci.yml` (fmt, clippy, test, frontend, `tauri build`), release-workflow
  с заготовкой подписи, обновить `architecture.md`/ADR по фактическим решениям,
  чек-лист известных ограничений.

---

## Журнал выполнения

| Дата | Пункт | Результат проверки | Коммит |
|---|---|---|---|
| 2026-12-31 | T0.1 | `cargo check --workspace` — ok (placeholders) | fd18305 |
| 2026-12-31 | T1.1 | `cargo test -p wingui-core` — 34 passed; clippy/fmt ok | 733724f |
| 2026-12-31 | T0.4 | proto 29 + platform-win 14 + helper 12 tests passed; clippy/fmt ok; manifest requireAdministrator в exe; UAC-смоук manual (T4.4) | 3559e54 |
| 2026-12-31 | T0.2 | winget COM read PoC: version/sources/search/installed/upgrades работают; live-тест ok; WinMD обязателен рядом с exe; 8 unit + live; clippy/fmt ok | 578657f |
| 2026-12-31 | T1.2 | runtime 23 unit + 62 integration + 2 doc; testkit 3 unit + 5 integration + 1 doc — всё ok; clippy/fmt ok | e4e87f4 |
| 2026-12-31 | T0.3 | мутации COM: install→uninstall ripgrep (user scope) ok, отмена на Downloading (1000/1500 мс) → Cancelled, чтения во время install отвечают; 20 unit + doc; тестовый пакет удалён, следов нет; clippy/fmt ok | d185837 |
| 2026-12-31 | T2.1 | WingetProvider read: 46 unit + 7 live passed (status Ready 1.30.320, search git 5 hits, details Git.Git 81 версий, installed 272, upgrades 33); ARP-ids не проходят PackageRef::validate — вопрос к T2.2/T3.1; clippy/fmt ok | c647c00 |
| 2026-12-31 | T1.3 | Tauri 2 backend: 28 tests passed (18 unit + 2 event_pump + 8 ipc_flow); bindings.ts сгенерирован (19 команд, app://event); clippy/fmt ok; GUI smoke — T1.5 | 6ebae10 |
| 2026-12-31 | T3.1 | WingetProvider mutations + CLI pin/export: 83 unit + live export passed (97 пакетов, версии включены, temp удалён); capabilities install/uninstall/upgrade/pinning/rich_progress=true; clippy/fmt ok | 13073ff |
| 2026-12-31 | T3.2 | runtime settings-aware UpgradeAll, DataChanged(History), JobError tests; 109 tests passed + live AppService+WingetProvider (Ready 1.30.320, search 5, details 81 версий, installed 272/83 ARP, upgrades 33); clippy/fmt ok | fcef57a |
| 2026-12-31 | T1.4 | frontend shell: typecheck/lint/build ok; 12 файлов / 66 тестов; dist собран; desktop cargo tests 28 ok | eecc0e2 |
| 2026-12-31 | T1.5 | smoke: окно открывается, UI рендерится (скриншоты dev и embedded), provider Ready, бейдж обновлений 2, `ui_ready` вызывается, закрытие graceful (exit 0); исправлен devUrl/Vite host на 127.0.0.1 (Vite слушал ::1 → ERR_CONNECTION_REFUSED) | 05d68c1 |
| 2026-12-31 | T4.1 | helper: 95 тестов (proto 29, platform-win 23, helper 43) passed; DACL/SID/impersonation/name-check; реальные мутации через WingetProvider в сервере (FakeProvider в тестах); WinMD и манифест на месте; clippy/fmt ok; UAC-смоук manual (T4.4) | 5f096a4 |
| 2026-12-31 | T2.2 | desktop default → WingetProvider (fake по WPH_FAKE_PROVIDER=1); WinMD копируется рядом с win-package-hub.exe (debug/release); ARP-id валидны (272 installed, 0 fail validate); live runtime+desktop tests ok (Ready 1.30.320, installed 272, upgrades 33, details ARP → not_found); core/winget/runtime/testkit/desktop tests + clippy/fmt ok; frontend 66 tests ok | 7bda988 |
| 2026-12-31 | T4.2 | ElevationBroker + маршрутизация Machine-scope в helper: runtime 20 elevated tests + все 383+ workspace тестов зелёные (после правки 2 тестов дрейфа ARP-id), desktop 30, фронт 67; clippy/fmt ok; production-транспорт PipeHelperTransport, HelperState/HelperStateChanged, helper_stop/restart; UAC-смоук manual (T4.4) | 7adcb82 |
| 2026-12-31 | T2.3 | фронт на реальных данных: 16 файлов / 107 тестов, typecheck/lint/build ok; реальный read-only smoke через CDP: провайдер Ready 1.30.320, Updates badge 33, Installed 272 (175 «Локальная запись»), поиск git → 50/truncated, детали Git.Git (81 версия), ошибка timeout с retry; ARP/Unknown UX исправлены | d2ef7f5 |
| 2026-12-31 | T4.3 | helper UI: индикатор в sidebar, карточка в Sources (stop/restart), waiting_for_elevation (UAC) в JobCard/JobDock/ActiveJobInline, админ-ретрай для requires_elevation/helper_uac_declined, баннер helper_lost с обновлением списков/перезапуском, маппинг всех helper-кодов; 19 файлов / 157 тестов, typecheck/lint/build ok | ecd21e4 |
| 2026-12-31 | T3.3 | тосты завершения single/batch с защитой от дублей/resync, «Повторить с принятием соглашений» (package; source — пояснение), upgrade-запросы из настроек, ARP без upgrade/install, копирование лога; 20 файлов / 186 тестов, typecheck/lint/build ok | 6527458 |
| 2026-12-31 | T3.4 (прогон 1) | реальный UI smoke через CDP: отмена через UI (118 мс, пакет не установлен), install ripgrep 2.8 с, uninstall 259 мс, тосты/история/логи ок, очистка подтверждена; НАЙДЕН дефект: устаревший installed/upgrades в живой COM-сессии (лечится перезапуском) → T3.4a | 75f0ded |
| 2026-12-31 | T3.4a + T3.4 | фикс: ComSession read-воркера сбрасывается FIFO-командой после любой мутации; gated live-тест 272→273→272 (40 с) и повторный UI-smoke без перезапуска (автообновление Installed/Discover ~7 с после тоста, очистка подтверждена); workspace 39 сьютов ok, clippy/fmt ok; T3.4 закрыт | 6ed555f |
| 2026-12-31 | T5.5 | file-logging `<data_dir>/logs/win-package-hub.log.*` + ротация 14 дн., panic hook, retention только терминальных job'ов (на старте и при смене настроек), диагностика (get/export через rfd, open_logs_folder, report_frontend_error) + секция в Settings; 399 passed / 0 failed, frontend 22 файла / 194 теста; clippy/fmt ok | 4eb8e36 |
| 2026-12-31 | T5.3 | tray (toggle/double-click, меню open/exit), close-to-tray, подтверждение выхода при активных job'ах (rfd), single-instance, уведомления Windows из Rust (job/батчи, только при скрытом/неактивном окне); 53 unit desktop + smoke 5 сценариев (close-to-tray, second instance 241 мс, exit 77 мс, confirm exit, notifications, tray clicks); workspace 39 сьютов ok, frontend 194 теста; manual: реальный тост/AUMID | см. `feat(tray)` |

---

## Улучшения после MVP (сессия 2)

### U1. Источники (чтение + фильтр Discover) и UX-полировка — `[x]`
- **Мотивация:** страница «Источники» — заглушка; в Discover нет фильтра по источнику (поиск по умолчанию идёт и по медленному msstore); в истории/тостах/уведомлениях заголовки задач на английском (`Install …`), для uninstall показывается фаза «Установка»; в sidebar имя провайдера обрезается («Windows Package Ma…»).
- **Backend:** `PackageProvider::sources()` (опциональный, default `Unsupported`), реализация в `WingetProvider` (через существующий `list_sources`) и `FakeProvider`; `AppService::list_sources(provider)`; Tauri-команда `list_sources(provider) -> SourceInfoDto[]`; перегенерация `bindings.ts`; тесты.
- **Frontend:** реальный список источников на странице Sources (name, id, type, argument, explicit; loading/error/empty/retry); фильтр источника в Discover («Все источники» + список, значение — `name` источника; `SearchQuery.sources = [name] | null`; ключ запроса включает sources; ошибка загрузки источников не ломает поиск); обновить тексты-заглушки. Добавление/удаление/refresh источников и согласия — остаются на T5.1.
- **UX-полировка:** русские заголовки задач в UI/тостах/уведомлениях ОС (по action/target, без изменения persisted `job.title`); контекстная подпись фазы (для uninstall — «Удаление», upgrade — «Обновление» и т.п.); короткое имя провайдера в sidebar (`winget`) с полным именем в tooltip/aria; тесты обновить/добавить.
- **Проверка:** workspace tests, clippy/fmt, frontend typecheck/lint/test/build; при возможности — read-only реальный smoke (Sources показывает 3 источника, Discover с фильтром `winget` ищет быстрее).
- **Статус:** выполнено (2026-12-31). Workspace 39 сьютов / 429+ passed, 0 failed; frontend 23 файла / 213 тестов; live `sources()` — 3 источника; реальный CDP smoke: Sources показывает `msstore`/`winget`/`winget-font`, Discover с фильтром `winget` ищет «git» ~2,1 с вместо ~4,1 с. Дополнительно исправлен флейки-тест retention (`active_log.exists()` ждал первую строку лога). Коммит см. `feat(sources-ui)`.
