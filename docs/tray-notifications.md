# Tray, single instance, уведомления и завершение (T5.3)

Документ описывает поведение desktop-оболочки `win-package-hub` в части системного трея,
single-instance, close-to-tray, подтверждения выхода при активных операциях и нативных
уведомлений Windows. IPC-контракт (`docs/ipc.md`) не менялся: новых команд и событий нет,
`apps/desktop/src/bindings.ts` не изменялся, capabilities остались `core:default` (фронтенд
не получает ни notification-, ни fs/shell-прав — уведомления отправляются только из Rust).

## Файлы и зависимости

- `apps/desktop/src-tauri/Cargo.toml`:
  - `tauri = { version = "2", features = ["tray-icon"] }` (`tauri 2.13.1`, `tray-icon 0.27.0`);
  - `tauri-plugin-single-instance = "2"` → `2.5.5`;
  - `tauri-plugin-notification = "2"` → `2.8.1` (`notify-rust 4.19.1`).
- `apps/desktop/src-tauri/src/lifecycle.rs` — новый модуль: tray-иконка и меню, клики по
  трею, close-to-tray, подтверждение выхода, single-instance callback и чистые функции
  решений (`close_decision`, `exit_request_decision`, `TrayClickGate`).
- `apps/desktop/src-tauri/src/notifications.rs` — новый модуль: чистая функция
  `notification_for_event`, `NotificationTracker`, фоновая задача-подписчик и отправка через
  `tauri-plugin-notification`.
- `apps/desktop/src-tauri/src/state.rs` — новые атомарные флаги `DesktopState`: `exiting`,
  `window_dismissed`, `tray_available`, `exit_dialog_open` (+ методы).
- `apps/desktop/src-tauri/src/lib.rs` — подключение плагинов (`single-instance` первым,
  `notification`), `Builder::on_window_event(lifecycle::on_window_event)`, модули `lifecycle`
  и `notifications`.
- `apps/desktop/src-tauri/src/bootstrap.rs` — `setup`: управление `DesktopState`, pump
  событий, второй подписчик для уведомлений, создание трея с логированием, `start()`,
  fallback-таймер окна с учётом `window_dismissed`/`exiting`.
- `apps/desktop/src-tauri/src/commands.rs` — `ui_ready` не показывает окно, если пользователь
  уже успел скрыть его в трей до завершения первичной синхронизации фронтенда (док-комментарий
  команды не менялся, чтобы не перегенерировать `bindings.ts`).
- `apps/desktop/src/lib/i18n.ts` — подсказки настроек `settings.ui.closeToTrayHint` и
  `settings.ui.notificationsHint` (убран текст «Зарезервировано…»).

## Поведение

### Single instance

`tauri-plugin-single-instance` (`2.5.5`) регистрируется первым плагином. Второй запуск
`win-package-hub.exe` не доходит до `setup`: плагин передаёт аргументы и cwd первому процессу
(`AllowSetForegroundWindow` для его окна) и завершается с кодом `0`. Колбэк первого процесса
`lifecycle::on_second_instance` вызывает `show_main_window` (show + unminimize + set_focus) —
окно появляется и на переднем плане, даже если было скрыто в трей. В лог пишутся
`second instance launch forwarded; activating the main window` и
`main window shown reason="second instance"`.

### Tray

- Иконка: `TrayIconBuilder::with_id("main-tray")`, иконка — `app.default_window_icon()`
  (из `bundle.icon`, `icons/icon.ico` — SIGNAL-иконка), tooltip `win-package-hub`,
  `show_menu_on_left_click(false)`.
- Меню: «Открыть win-package-hub» (`open`) → show/unminimize/focus; separator; «Выход» (`exit`) →
  `request_exit`.
- Клик левой кнопкой: одиночный клик переключает окно (видимо → скрыть в трей, скрыто →
  показать/сфокусировать). Двойной клик всегда показывает/фокусирует окно.
  Windows присылает двойной клик как `Click(Down)`, `Click(Up)`, `DoubleClick`, `Click(Up)`,
  поэтому одиночный клик применяется через `TRAY_SINGLE_CLICK_DELAY = 250 мс`, а
  `TrayClickGate` (чистая машина состояний) отменяет отложенный toggle при double-click и
  «съедает» завершающий `Click(Up)`. Это покрыто unit-тестами.
- Ошибка создания трея (`create_tray`) логируется `tracing::warn!`, приложение продолжает
  работу без трея, `tray_available = false`; в этом случае close-to-tray игнорируется —
  окно никогда не скрывается без иконки, через которую его можно вернуть.
- Успешное создание: `tracing::info!(tray_id = "main-tray", "system tray icon created")`.

### Close-to-tray и подтверждение выхода

`lifecycle::on_window_event` обрабатывает `WindowEvent::CloseRequested` окна `main`.
Настройка `settings.ui.close_to_tray` и число активных job'ов (`svc.list_jobs().len()`)
читаются в момент события, поэтому изменения настроек применяются сразу.

`close_decision(exiting, close_to_tray, tray_available, active_jobs)`:

| exiting | close_to_tray | tray_available | active_jobs | Решение |
|---|---|---|---|---|
| true | любое | любое | любое | `AllowClose` (выход уже идёт) |
| false | true | true | любое (0 или >0) | `HideToTray`: `prevent_close()` + `window.hide()`; приложение, runtime, логи и job'ы продолжают работать; `shutdown`/`flush` не вызываются |
| false | true | false | 0 | `AllowClose` (нет трея — не скрываем окно) |
| false | true | false | >0 | `ConfirmExit` |
| false | false | любое | 0 | `AllowClose`: окно закрывается, Tauri завершает event loop → `RunEvent::Exit` → `shutdown_runtime` + `flush_app_logs`, exit code 0 |
| false | false | любое | >0 | `ConfirmExit`: `prevent_close()` + нативный диалог |

`request_exit(app)` (пункт трея «Выход» и ветка `ConfirmExit`) использует
`exit_request_decision(exiting, dialog_open, active_jobs)`:

| exiting | dialog_open | active_jobs | Решение |
|---|---|---|---|
| true | любое | любое | `Ignore` |
| false | true | любое | `Ignore` (защита от стека диалогов) |
| false | false | 0 | `ExitNow`: `mark_exiting()` + `app.exit(0)` |
| false | false | >0 | `ConfirmExit`: диалог |

Диалог подтверждения — `rfd::MessageDialog` (`Warning`, `YesNo`, заголовок «Выход из win-package-hub»,
текст «Есть активные операции. Остановить их и выйти?»), показывается в
`tauri::async_runtime::spawn_blocking`, event loop не блокируется. Флаг открытого диалога —
`DesktopState::begin_exit_dialog()` (atomic compare-exchange). «Нет» — приложение продолжает
работу; «Да» — `mark_exiting()` + `app.exit(0)`. `AppHandle::exit(0)` доставляет
`RunEvent::Exit`, где `bootstrap::shutdown_runtime` выполняет `svc.shutdown()` (активные job'ы
получают `Interrupted(AppExit)` и сохраняются в историю), затем `flush_app_logs()`; процесс
завершается с кодом 0.

`ui_ready` и fallback-таймер: `DesktopState::mark_window_dismissed()` выставляется при скрытии
окна в трей (close-to-tray или клик по трею). `should_skip_window_fallback()` =
`ui_ready || window_dismissed || exiting`, поэтому окно, скрытое в трей до `ui_ready`, не
«всплывает» ни по 3-секундному таймеру, ни по позднему `ui_ready`; показать его может только
явное действие пользователя (клик/меню трея, второй экземпляр).

### Уведомления Windows

Уведомления отправляются только из Rust: `app.notification().builder().title(..).body(..).show()`
(`tauri_plugin_notification::NotificationExt`). Отдельная фоновая задача
(`notifications::spawn_notification_task`) подписана на `svc.subscribe()` своим receiver'ом
(независимо от `app://event` pump) и подписывается до `AppService::start()`.

Чистая функция
`notification_for_event(event, previous_job_state, previous_batch_state, NotificationContext) -> Option<NotificationSpec>`
принимает решение по одному событию; `NotificationTracker::observe` хранит последние состояния
job'ов/батчей (`HashMap` по id), поэтому уведомление возникает только при переходе в
терминальное состояние:

- `NotificationContext { enabled, window_visible, window_focused }`;
  `should_notify() = enabled && (!window_visible || !window_focused)`. При активном
  (видимом и сфокусированном) окне уведомления не отправляются — достаточно in-app тостов;
  при скрытом в трее или нефокусированном/свёрнутом окне — отправляются.
- `settings.ui.notifications == false` — уведомления не отправляются (состояния при этом
  всё равно запоминаются, чтобы повторные ревизии уже завершённых job'ов не «выстрелили»
  после включения настройки или скрытия окна).
- Одиночный job (`batch_id == None`), переход из активного состояния (или первое появление
  job'а сразу в терминальном состоянии — например, подписчик отстал) в терминальное:
  - `succeeded` → title «Установлено: <title>» / «Удалено: <title>» / «Обновлено: <title>»
    (прочие действия — «Готово: <title>»); body — «Версия X» (если есть `installed_version`)
    и/или «Требуется перезагрузка» (если `outcome.reboot_required`), иначе «Операция
    выполнена успешно»;
  - `failed` → title «Не удалось выполнить: <title>»; body — `error.message` + «(код: <code>)»
    (или «Код ошибки: <code>», если сообщение пустое);
  - `cancelled` → title «Отменено: <title>», body «Операция отменена».
- Job'ы, входящие в батч (`batch_id != None`), индивидуально не уведомляют.
- Батч, переход в терминальное состояние (повторные ревизии уже терминального батча молчат):
  - `completed` → «Обновление завершено» / «Обновлено X из Y»;
  - `completed_with_errors` → «Обновление завершено с ошибками» / «Успешно: X · Ошибок: Y»
    (+ « · Отменено: Z», если `cancelled > 0`);
  - `cancelled` → «Обновление отменено» / «Выполнено X из Y».
- `interrupted` (в т.ч. `helper_lost`) не уведомляет: выход из приложения инициирован
  пользователем, а потеря helper'а уже показывает глобальный баннер в приложении — тост бы
  его дублировал, и в `helper_lost` уведомление не нужно.

Отправка логируется: `tracing::info!(title, body, "notification shown")` при `Ok(())` и
`tracing::warn!(..., "failed to show desktop notification")` при ошибке плагина; ошибка не
прерывает задачу. При `RecvError::Lagged` пишется `tracing::warn!`, задача продолжает работу;
при закрытии шины событий (shutdown) задача завершается.

## Логи диагностики

| Событие | Строка лога (target `wingui_desktop_lib::…`) |
|---|---|
| Tray создан | `INFO …::bootstrap: system tray icon created tray_id="main-tray"` |
| Tray не создан | `WARN …::bootstrap: failed to create the system tray icon; …` |
| Клик по трею скрыл/показал окно | `INFO …::lifecycle: main window hidden to tray reason="tray click"` / `main window shown reason="tray click"` |
| Двойной клик | `INFO …::lifecycle: main window shown reason="tray double click"` |
| Второй экземпляр | `INFO …::lifecycle: second instance launch forwarded; activating the main window` + `main window shown reason="second instance"` |
| Закрытие → трей | `INFO …::lifecycle: main window close requested: hidden to tray active_jobs=N` |
| Закрытие (allow) | `INFO …::lifecycle: main window close requested: allowing the window to close active_jobs=0 exiting=false` |
| Закрытие при активных job'ах | `INFO …::lifecycle: main window close requested with active jobs: confirming exit active_jobs=N` |
| Диалог выхода | `INFO …::lifecycle: active jobs present; showing the exit confirmation dialog` → `exit confirmed by user; leaving the event loop result=Yes` / `exit cancelled by user; keeping the application running result=No` |
| Выход из трея без job'ов | `INFO …::lifecycle: application exit requested; leaving the event loop reason="no active jobs"` |
| Штатный выход (как раньше, T5.5) | `INFO …::bootstrap: application is exiting; shutting down the runtime` → `shutting down application service` → `runtime shutdown complete` |
| Уведомление | `INFO …::notifications: notification shown title=… body=…` / `WARN …::notifications: failed to show desktop notification …` |
| Fallback окна пропущен | `DEBUG …::bootstrap: window fallback skipped` |

## Smoke-проверка (2026-12-31)

Сборка: `cd apps/desktop; npm run tauri -- build --debug --no-bundle` →
`target\debug\win-package-hub.exe` (debug, встроенный фронтенд). Все сценарии — `WPH_FAKE_PROVIDER=1`,
отдельный временный `WPH_DATA_DIR` в `%TEMP%\opencode\win-package-hub-smoke\dataN`; реальные
установки/UAC не использовались. Вспомогательные скрипты smoke лежат только в
`%TEMP%\opencode\win-package-hub-smoke` (в репозиторий не добавлялись). Сообщения окну отправлялись
через Win32: `PostMessage(hwnd, WM_CLOSE)` — окну `main`; tray-клики — `PostMessage` окну
`tray_icon_app` (`WM_USER_TRAYICON = 6002`, `lparam` = `WM_LBUTTONUP`/`WM_LBUTTONDBLCLK`);
подтверждение диалога — `WM_COMMAND` с `IDYES=6` / `IDNO=7`. Задания создавались через CDP
(`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`,
`window.__TAURI_INTERNALS__.invoke('submit_job', …)`).

### Тест 1 — close-to-tray + single instance

- Запуск (close_to_tray по умолчанию `true`): pid1=13684, окно `main` видимо через 1156 мс;
  в логе `system tray icon created tray_id="main-tray"`, в списке окон процесса есть
  `tray_icon_app`.
- `WM_CLOSE` окну `main` (hwnd=16909610): процесс жив, окно `hidden`, в логе
  `main window close requested: hidden to tray active_jobs=0`; строк
  `application is exiting` / `runtime shutdown` нет.
- Второй экземпляр того же exe с теми же env: pid2=26296 завершился за **241 мс** с кодом
  **0**; pid1 жив; окно `main` снова `visible`; в логе:
  `second instance launch forwarded; activating the main window argc=1 cwd=…` и
  `main window shown reason="second instance"`.
- После проверки pid1 снят `Stop-Process -Force` (поэтому в этом тесте нет штатного shutdown).

### Тест 2 — обычный выход при `ui.close_to_tray = false`

- `data2\settings.json` (schema_version 1, `ui.close_to_tray=false`, остальное по умолчанию),
  pid1=24956, окно видимо.
- `WM_CLOSE` окну `main`: процесс завершился за **77 мс**, exit code **0**; в логе:
  `main window close requested: allowing the window to close active_jobs=0 exiting=false` →
  `application is exiting; shutting down the runtime` → `shutting down application service` →
  `runtime shutdown complete`. Те же строки — в stdout debug-сборки.

### Тест 3 — уведомления при скрытом окне (FakeProvider, CDP)

- pid1=4700, окно `main` видимо и в фокусе (`GetForegroundWindow` = hwnd окна,
  `document.hasFocus()=true`).
- Установка `fake:Git.Git` при активном окне: job завершился `succeeded`, строки
  `notification shown` в логе **нет**.
- `WM_CLOSE` → окно скрыто в трей (`hidden to tray`). Установка `fake:Mozilla.Firefox` при
  скрытом окне: job `succeeded` → в логе
  `notification shown title=Установлено: Install Mozilla.Firefox body=Версия 134.0`; окно
  осталось скрытым. Отмена `fake:7zip.7zip` → `notification shown title=Отменено: Install 7zip.7zip body=Операция отменена`.
- После теста: процессов win-package-hub нет, порт 9222 не слушается. Реальный показ тоста Windows —
  см. «Ручные проверки».

### Тест 4 — подтверждение выхода при активных job'ах (`ui.close_to_tray = false`)

- pid1=27300. Раунд 1: 2 активных job'а (`fake:Git.Git`, `fake:Mozilla.Firefox`), `WM_CLOSE` →
  окно не закрылось (`prevent_close`), появилось нативное окно `#32770` с заголовком
  «Выход из win-package-hub»; в логе `main window close requested with active jobs: confirming exit active_jobs=2`
  и `active jobs present; showing the exit confirmation dialog`. Ответ «Нет» (`WM_COMMAND
  IDNO=7`): `exit cancelled by user; keeping the application running result=No`, процесс жив,
  окно видимо, job'ы доработали до `succeeded`.
- Раунд 2: 3 активных job'а (`fake:7zip.7zip`, `fake:Microsoft.VisualStudioCode`,
  `fake:Notepad++.Notepad`), `WM_CLOSE` → диалог → «Да» (`WM_COMMAND IDYES=6`): процесс
  завершился за **632 мс**, exit code **0**; в логе `exit confirmed by user; leaving the event loop result=Yes`
  → `application is exiting; shutting down the runtime` → `shutting down application service`
  → `runtime shutdown complete`. В файлах `data4\jobs.sqlite3*` присутствует
  `interrupted.app_exit` — активные job'ы помечены `Interrupted(AppExit)` и сохранены.

### Тест 5 — клики по трею (имитация сообщений `tray_icon_app`)

- pid1=4732; `WM_USER_TRAYICON` + `WM_LBUTTONUP`: окно `visible` → `hidden`
  (`main window hidden to tray reason="tray click"`), затем `hidden` → `visible`
  (`main window shown reason="tray click"`).
- Скрытие + последовательность двойного клика (`WM_LBUTTONDOWN`, `WM_LBUTTONUP`,
  `WM_LBUTTONDBLCLK`, `WM_LBUTTONUP`): окно показано сразу
  (`main window shown reason="tray double click"`), через 950 мс остаётся видимым — отложенный
  одиночный toggle отменён, завершающий `WM_LBUTTONUP` поглощён.

После всех тестов процессов `win-package-hub` нет, порт 9222 свободен.

## Ручные проверки и ограничения

- **Реальный тост Windows.** `tauri-plugin-notification` на Windows работает корректно только
  для установленного приложения с зарегистрированным AUMID (ярлык в меню «Пуск»/установщик,
  T6.1). В dev-сборке (`target\debug`, `target\release`) плагин не задаёт `app_id`, поэтому
  Windows показывает уведомление от имени PowerShell (имя/иконка), либо тост может не
  появиться. Кроме того, `NotificationBuilder::show()` внутри плагина запускает фоновую
  задачу и не возвращает ошибки ОС, поэтому строка `notification shown` в логе означает
  «уведомление принято плагином без ошибки API», а не гарантию видимого тоста. Фактическое
  появление/вид/клик по тосту нужно проверить вручную на установленной сборке после T6.1.
- **Иконка и меню трея.** Создание трея и обработчики кликов проверены логом и имитацией
  сообщений; визуальный вид SIGNAL-иконки (`icons/icon.ico`) в области уведомлений и ручные
  клики по пунктам меню «Открыть win-package-hub»/«Выход» мышью — ручная проверка. Пункты меню
  вызывают те же `show_main_window` / `request_exit`,
  что проверены в тестах 1, 4, 5 и unit-тестами; ветка «Выход» без активных job'ов
  (`exit_now` → `app.exit(0)`) отдельно проверяется этим же путём при ручном клике.
- **Тексты.** Пункты меню трея, заголовок/текст диалога подтверждения и тексты уведомлений
  сейчас на русском (как и весь UI); локализация ru/en — T5.4. Кнопки диалога «Да/Нет»
  локализует сама Windows.
- **Повторный вход в диалог.** Пока диалог открыт, повторные `CloseRequested`/«Выход»
  игнорируются (`exit_dialog_open`); после ответа флаг снимается.

## Что осталось для следующих задач

- **T5.4 (Settings/i18n/updater):** перевод текстов трея/диалога/уведомлений через i18n
  (сейчас строки в `lifecycle.rs`/`notifications.rs` — русские константы); при отложенном
  применении обновления (`tauri-plugin-updater`) учитывать активные job'ы через
  `svc.list_jobs()`; при желании — tooltip трея с числом активных операций (обновлять по
  событиям `JobUpdated`/`BatchUpdated`).
- **T6.1 (установщик):** регистрация AUMID (ярлык/установщик) для реальных тостов
  Windows; проверка тостов, иконки и меню трея на установленной
  сборке.
- **T6.2 (QA-матрица):** ручные сценарии — клики по меню трея, тост при скрытом окне и в
  фокусе, отмена/выход при активных job'ах, второй экземпляр, поведение при `helper_lost`.
