# Smoke T3.4 — мутации через UI на реальном winget

Дата: 2026-12-31 (UTC-логи; локальное время машины UTC+3). Пункт плана T3.4: реальный
end-to-end smoke мутаций **через UI приложения** (без CLI/backend напрямую) для
безопасного тестового пакета, только `scope: user`, без админ-прав.

## Окружение и сборка

- Машина: Windows 11 Pro 10.0.26200 (Build 26200), x64, medium IL (без UAC).
- `winget` 1.30.320; провайдер в приложении — `Windows Package Manager · Готов · 1.30.320`.
- Сборка (из `apps/desktop`):
  - `npm run build` — OK (`dist/assets/index-DOadZMOn.css`, `dist/assets/index-B7uK6F07.js`);
  - `npm run tauri -- build --debug --no-bundle` — OK,
    `target/debug/win-package-hub.exe` (23 696 896 байт, 31.12.2026 19:15:49), WinMD скопирован
    `build.rs`.
- Запуск: `target/debug/win-package-hub.exe` с чистым `WPH_DATA_DIR=C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34\data`,
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`, **без**
  `WPH_FAKE_PROVIDER`.
- Управление UI — через WebView2 CDP (`http://127.0.0.1:9222/json/list`,
  `Runtime.evaluate` с `awaitPromise:true, returnByValue:true`, клики по реальным
  DOM-элементам, нативные setter'ы + `input`/`change` для React-контролов). Подход и
  скрипты переиспользованы из `win-package-hub-smoke-final2`; рабочие скрипты, JSON-результаты и
  скриншоты лежат в `C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34\`.
- Фронтенд и backend в рамках задачи **не менялись** (реального UI-бага, требующего
  правки `apps/desktop/src/**`, не найдено; найден backend-дефект — см. раздел «Дефекты»).

## Тестовый пакет и подготовка

- Пакет: `BurntSushi.ripgrep.MSVC` (portable zip, 1,7 МБ; `RipGrep MSVC`, издатель
  `BurntSushi`, источник `winget`), версия 16.0.0.
- До начала: `winget list --id BurntSushi.ripgrep.MSVC --exact --disable-interactivity` →
  «Не найдены установленные пакеты, соответствующие введенным условиям.» (код
  `-1978335212`); в `%LOCALAPPDATA%\Microsoft\WinGet\Packages` и `...\Links` совпадений
  `ripgrep|BurntSushi|rg` нет; процессов `win-package-hub`/`rg` и слушателя порта 9222 нет.
- Согласия пакета не потребовались: установка с `checkboxes = [false, false]` (принять
  условия / не ставить зависимости) завершилась `Success`; кнопка «Повторить с принятием
  соглашений» не понадобилась.

## Сценарий A — отмена установки через UI

Шаги и фактические наблюдения (все времена — от клика «Установить» в диалоге):

1. Discover → поиск `ripgrep` (9 совпадений, ожидание 1 677 мс) → выбран
   `BurntSushi.ripgrep.MSVC` (детали открылись сразу, бейдж «Не установлен»).
2. «Установить» → диалог «Установка пакета» (открылся за 12 мс). Выставлено:
   версия `__latest__` («Последняя доступная (16.0.0)»), scope `user` («Только для меня»),
   mode `silent` («Тихая»), согласия — по умолчанию `false`/`false`.
3. Подтверждение. Таймлайн (CDP-поллинг ~12 мс в контексте страницы):
   - **17 мс** — диалог закрыт, в панели деталей появилась инлайн-карточка задачи:
     бейдж «Выполняется», `Install BurntSushi.ripgrep.MSVC`, кнопки «Открыть в
     «Активности»» и «Отменить»; JobDock: «Активные задачи: 1 · Install
     BurntSushi.ripgrep.MSVC · Открыть». Кнопка «Отменить» есть только в инлайн-карточке
     (в JobDock её нет). Кнопка найдена и нажата на **25 мс**.
   - **38 мс** — бейдж «Отмена…», из действий осталась только «Открыть в «Активности»»;
     JobDock: «Активные задачи: 1 · Отмена… Install BurntSushi.ripgrep.MSVC · Открыть»;
     тосты: «Задача установки добавлена в очередь» (`Install BurntSushi.ripgrep.MSVC`) и
     «Запрос на отмену отправлен».
   - **129 мс** — задача исчезла из активных; тост «Операция отменена: Install
     BurntSushi.ripgrep.MSVC»; в деталях снова бейдж «Не установлен» и кнопка
     «Установить».
4. Системный лог задачи (`data/logs/jobs/01a2cce4-826b-76dc-a91f-d7c108f53b3d.log`):
   - `16:17:37.390Z job started: Install winget:BurntSushi.ripgrep.MSVC@winget`;
   - `16:17:37.390Z winget install started: ... version=<latest> scope=User mode=Silent ... accept_package_agreements=false skip_dependencies=false`;
   - `16:17:37.508Z winget install status Cancelled: operation was cancelled`;
   - `16:17:37.508Z winget install finished: status=Cancelled: operation cancelled`;
   - `16:17:37.508Z job cancelled: ...`.
   То есть от старта установки до `Cancelled` — **118 мс**, от клика submit до
   терминального тоста — ~129 мс. История: «Install BurntSushi.ripgrep.MSVC · Отменено ·
   31.12.2026, 19:17 · 119 мс».
5. Отмена пришлась на старт задачи (состояние `running` → `cancelling` → `cancelled`),
   фаза «Загрузка» в UI не успела отобразиться (первый прогресс появился бы позже).
   Это соответствует сценарию «нажать «Отменить» как можно быстрее после появления job'а».
6. Проверка: `winget list --id BurntSushi.ripgrep.MSVC --exact --disable-interactivity` →
   «Не найдены установленные пакеты…» (код `-1978335212`); в `Packages`/`Links` следов
   пакета нет. Пакет после отмены **не установлен**, очистка не потребовалась.

## Сценарий B — установка и удаление через UI

### B.1. Установка (Discover → диалог → job)

1. Discover → поиск `ripgrep` (9 совпадений, 790 мс) → выбран
   `BurntSushi.ripgrep.MSVC` (детали из кэша, 0 мс; бейдж «Не установлен»).
2. «Установить» → диалог (10 мс). Выставлено и проверено после ре-рендера:
   версия `__latest__` («Последняя доступная (16.0.0)»), scope `user` («Только для меня»),
   mode `silent` («Тихая»), чекбоксы `[false, false]`.
3. Подтверждение; таймлайн (от submit):
   - 26 мс — «Выполняется», тост «Задача установки добавлена в очередь»;
   - 105 мс — подпись «Загрузка»; 181 мс — «Загрузка · 0 Б» (0 %);
   - 1 560 мс — «Загрузка · 717 КБ / 1,7 МБ» (41 %);
   - 1 639 мс — «Загрузка · 1,7 МБ / 1,7 МБ» (100 %);
   - 1 693 мс — «Установка» (100 %);
   - 2 086 мс — «Завершение»; 2 165 мс — «Завершение» (100 %);
   - **2 817 мс** — задача исчезла из активных, тост «Установлено»
     (`Install BurntSushi.ripgrep.MSVC`).
4. Системный лог задачи (`01a2cce5-53c9-7018-b36a-ba65f76c6f38`):
   - `16:18:30.988Z job started…`, `winget install started: … scope=User mode=Silent …`;
   - `16:18:31.077Z phase downloading`; `16:18:32.606Z phase installing`;
     `16:18:33.065Z phase finalizing`;
   - `16:18:33.795Z winget install finished: status=Success installed_version=16.0.0 reboot_required=false`;
   - `16:18:33.796Z job succeeded: Install winget:BurntSushi.ripgrep.MSVC@winget (installed_version=16.0.0)`.
   Длительность в истории — **2,8 с**.
5. После установки `winget list --id BurntSushi.ripgrep.MSVC --exact --disable-interactivity`:
   `RipGrep MSVC | BurntSushi.ripgrep.MSVC | 16.0.0 | winget` (код 0). Каталог пакета:
   `%LOCALAPPDATA%\Microsoft\WinGet\Packages\BurntSushi.ripgrep.MSVC_Microsoft.Winget.Source_8wekyb3d8bbwe`.

### B.2. Состояние UI после установки в той же сессии — дефект

Ожидалось: после `DataChanged(installed)` список «Установленные» и бейдж «Установлено»
обновятся автоматически. Фактически в **той же сессии приложения**:

- через 45 с после успеха (и сразу после терминального тоста) в деталях Discover всё ещё
  «Не установлен» и кнопка «Установить»; в строке результата нет бейджа «Установлено»;
- переход в «Установленные»: «Установлено: 272» (как до установки), поиск `ripgrep` —
  «Показано 0 из 272», пусто;
- ручная кнопка «Обновить» на странице «Установленные»: ожидание 3 575 мс, тост «Список
  установленных пакетов обновлён», но по-прежнему «Показано 0 из 272»;
- диагностический вызов IPC из WebView (только чтение, для локализации дефекта):
  `list_installed { provider: "winget", force: true }` → 3 391 мс, **272** записи, среди
  них нет `ripgrep`; `force: false` → 8 мс, 272; агрегированный `provider: null, force: true`
  → 272;
- при этом отдельный процесс `target/debug/winget-poc.exe installed --limit 0` (новый
  процесс, свежая COM-сессия) находит `RipGrep MSVC / BurntSushi.ripgrep.MSVC / 16.0.0 / winget`.

Вывод: фронтенд здесь ни при чём — backend в долгоживущей COM-сессии отдаёт устаревший
список даже при `force: true`. Подробности — в разделе «Дефекты».

Чтобы продолжить сценарий и проверить реальное состояние через UI, приложение штатно
закрыто (`CloseMainWindow`; в stdout — `application is exiting; shutting down the runtime`,
`runtime shutdown complete`) и запущено заново с тем же `WPH_DATA_DIR`. В свежей сессии:
провайдер «Готов · 1.30.320»; «Установленные» загрузились за 204 мс — «Установлено: 273»,
поиск `ripgrep` → «Показано 1 из 273», строка
`RipGrep MSVC · BurntSushi.ripgrep.MSVC · BurntSushi · winget · 16.0.0 · Неизвестно · Удалить`
(скриншот `installed-after-restart.png`).

### B.3. История и лог установки

Activity → «История» (в свежей сессии): строки
`Install BurntSushi.ripgrep.MSVC · Выполнено · ... · 2,8 с` и
`Install BurntSushi.ripgrep.MSVC · Отменено · ... · 119 мс`.
Развёрнутая запись установки: статус «Выполнено», id задачи
`01a2cce5-53c9-7018-b36a-ba65f76c6f38`, создана/начата 19:18:30, завершена 19:18:33,
длительность 2,8 с, источники `winget · winget`, outcome «Установленная версия: 16.0.0».
Кнопка «Открыть лог»: лог загрузился за 72 мс (891 символ), содержит строки провайдера:
`job started`, `winget install started` (`version=<latest> scope=User mode=Silent …`),
`phase downloading`, `phase installing`, `phase finalizing`,
`winget install finished: status=Success installed_version=16.0.0 reboot_required=false`,
`job succeeded … (installed_version=16.0.0)`.

Примечание: установленная версия в списке `Installed` отображается как «Неизвестно» —
winget для этого portable-пакета не сообщает scope (`scope: unknown`), это не ошибка UI.

### B.4. Удаление через UI

1. «Установленные» → поиск `ripgrep` → строка `RipGrep MSVC` → «Удалить».
2. Диалог «Удаление пакета»: «Удалить «RipGrep MSVC»?», факты: идентификатор
   `BurntSushi.ripgrep.MSVC`, источник `winget`, версия `16.0.0`, область «Неизвестно»,
   подсказка «Пакет будет удалён через провайдера winget. Ход выполнения появится в разделе
   «Активность».», кнопки «Отмена» / «Удалить». Селектов scope/mode в диалоге нет:
   `buildUninstallRequest` берёт scope из записи (`unknown → any`) и `mode: default`; в
   логе задачи подтверждено `scope=Any mode=Default` (скриншот `uninstall-dialog.png`).
3. Подтверждение «Удалить»; таймлайн:
   - 27 мс — диалог закрыт, в строке пакета инлайн-карточка «Выполняется
     Uninstall BurntSushi.ripgrep.MSVC», тост «Задача удаления добавлена в очередь»
     (`Uninstall BurntSushi.ripgrep.MSVC`);
   - 235 мс — подпись фазы «Установка» (см. наблюдения в «Дефектах»);
   - **287 мс** — карточка исчезла, тост «Удалено» (`Uninstall BurntSushi.ripgrep.MSVC`).
4. Системный лог задачи (`01a2cce9-6eaf-73e1-920c-a1c88f05b35f`):
   - `16:23:00.020Z job started: Uninstall winget:BurntSushi.ripgrep.MSVC@winget`;
   - `16:23:00.020Z winget uninstall started: package=… scope=Any mode=Default …`;
   - `16:23:00.237Z phase installing`; `16:23:00.272Z phase finalizing`;
   - `16:23:00.276Z winget uninstall finished: status=Success installed_version=- reboot_required=false`;
   - `16:23:00.277Z job succeeded: Uninstall …`.
   Длительность в истории — **259 мс**.
5. Очистка на машине подтверждена сразу после операции: `winget list --id
   BurntSushi.ripgrep.MSVC --exact --disable-interactivity` → «Не найдены установленные
   пакеты…» (код `-1978335212`); в `Packages` и `Links` совпадений нет.

### B.5. Состояние UI после удаления в той же сессии — тот же дефект

- В «Установленных» строка `RipGrep MSVC` осталась, счётчик «Показано 1 из 273» (ожидание
  автообновления 40 с — без изменений; скриншот `installed-after-uninstall.png`);
- диагностический IPC `list_installed { provider: "winget", force: true }` → 3 481 мс,
  **273** записи, `BurntSushi.ripgrep.MSVC` всё ещё в списке;
- то есть зеркальная ситуация: пакет уже удалён (CLI и файловая система), а долгоживущая
  COM-сессия приложения продолжает его возвращать.

### B.6. История и лог удаления

В «Истории» появилась запись `Uninstall BurntSushi.ripgrep.MSVC · Выполнено · ... · 259 мс`.
Развёрнутая запись: статус «Выполнено», id `01a2cce9-6eaf-73e1-920c-a1c88f05b35f`,
создана/начата/завершена 19:23:00, длительность 259 мс, источники `winget · winget`,
outcome «Выполнено» (без версии). Лог открылся (716 символов): `job started`,
`winget uninstall started: … scope=Any mode=Default …`, `winget uninstall: phase installing`,
`phase finalizing`, `winget uninstall finished: status=Success installed_version=- reboot_required=false`,
`job succeeded: Uninstall …`.

### B.7. Проверка после перезапуска (актуальное состояние)

Приложение закрыто и запущено заново с тем же `WPH_DATA_DIR` (свежая COM-сессия):

- провайдер: «Windows Package Manager · Готов · 1.30.320»;
- «Установленные»: «Показано 0 из 272», поиск `ripgrep` — 0 строк, пустое состояние
  «Ничего не найдено»;
- Discover → поиск `ripgrep`: «Найдено: 9», строка `R RipGrep MSVC · winget ·
  BurntSushi.ripgrep.MSVC · BurntSushi · 16.0.0`, бейджи строки — только `["winget"]`
  (без «Установлено»); в деталях — «Не установлен», кнопка «Установить»;
- «История» сохранилась между запусками: 3 записи — `Uninstall … Выполнено` (259 мс),
  `Install … Выполнено` (2,8 с), `Install … Отменено` (119 мс).

## Дефекты

### 1. Backend: устаревший список `installed`/`upgrades` в долгоживущей COM-сессии после мутаций (не исправлялся)

- **Симптом:** после успешных install/uninstall через UI список «Установленные», бейдж
  «Установлено» в Discover и `list_installed` (включая `force: true` и кнопку «Обновить»)
  не отражают изменение до перезапуска приложения. В свежем процессе всё корректно.
- **Локализация:** фронтенд вызывает `list_installed` (в т.ч. с `force: true`), runtime
  обходит свой кэш (`QueryService::installed_for(force=true)`) и вызывает
  `WingetProvider::installed()` → `WingetClient::installed(0)`. Провайдер переиспользует
  один лениво созданный `Arc<WingetClient>` (`crates/winget/src/provider.rs`), а его
  `ComSession` живёт на CO MTA-потоке и кэширует композитный локальный каталог
  `local_catalog` (`crates/winget/src/com/session.rs`: поле `local_catalog`,
  `ensure_local_catalog()`, `reset_local_catalog()`), который используется и в
  `installed()`, и в `upgrades()`. Новый процесс (`winget-poc installed`) и
  перезапущенное приложение видят актуальные данные, тот же процесс — нет.
  `reset_local_catalog()` вызывается только в `lookup_installed_version()` (retry-ветка
  после install/upgrade, `crates/winget/src/com/mutate.rs`) и не вызывается после
  uninstall; судя по наблюдаемому поведению, сброса только `local_catalog` (или его
  срабатывания) недостаточно — возможно, требуется пересоздавать COM-сессию/`PackageManager`
  или сам `WingetClient` после мутации. Точную причину и фикс должен определить
  backend-владелец.
- **Доказательства:**
  - install: в логе `winget install finished: status=Success installed_version=16.0.0`
    (16:18:33.795Z), `winget list` и `winget-poc installed` видят пакет 16.0.0, а
    `list_installed force=true` из того же процесса — 272 записи без пакета (3 391 мс),
    «Обновить» в UI — «Показано 0 из 272»; после перезапуска — 273 записи и пакет в UI;
  - uninstall: в логе `winget uninstall finished: status=Success`, `winget list` — «не
    найдены», а `list_installed force=true` из того же процесса — 273 записи с пакетом
    (3 481 мс); после перезапуска — 272 без пакета.
- **Влияние на T3.4:** автоматическое обновление списков после `DataChanged(installed)`
  в одной сессии end-to-end не подтверждается по вине backend; uninstall через UI удалось
  выполнить только после перезапуска (пакет установлен через UI, удалён через UI).
- **Backend не менялся** (по условию задачи); данные и окружение не повреждены.

### 2. Наблюдения (не блокируют, не исправлялись)

- Заголовок задачи, приходящий из backend, — `Install <id>` / `Uninstall <id>`
  (английский префикс) и отображается в тостах/истории как есть.
- В инлайн-прогрессе uninstall на ~0,2 с показывается подпись фазы «Установка» (фаза
  `installing` маппится в общий ярлык «Установка» независимо от действия).
- `log_path` в системном логе указывает на `%TEMP%\win-package-hub-logs\<job-id>.log`, но файл там
  не появился (каталог `%TEMP%\win-package-hub-logs` отсутствовал); сам системный лог задачи
  пишется в `WPH_DATA_DIR\logs\jobs` и доступен в UI.
- `window.close()` через CDP окно не закрывает (процесс остаётся жив); штатное закрытие
  выполнено через `CloseMainWindow` (см. ниже).

## Очистка и завершение приложения

- Приложение закрывалось штатно через `CloseMainWindow` (4 запуска: сценарии A/B,
  проверка после установки + uninstall, проверка после удаления, финальная проверка кода
  выхода). Во всех запусках stdout заканчивается строками
  `INFO wingui_desktop_lib::bootstrap: application is exiting; shutting down the runtime`
  и `INFO wingui_desktop_lib::bootstrap: runtime shutdown complete`, stderr пуст; в
  финальном запуске (pid 676, `stdout4.log`) зафиксирован `exit code = 0`.
- Итоговые проверки очистки (после удаления через UI):
  - `winget list --id BurntSushi.ripgrep.MSVC --exact --disable-interactivity` →
    «Не найдены установленные пакеты, соответствующие введенным условиям.»
    (код `-1978335212`);
  - `%LOCALAPPDATA%\Microsoft\WinGet\Packages` — совпадений `ripgrep|BurntSushi`: 0;
  - `%LOCALAPPDATA%\Microsoft\WinGet\Links` — совпадений `rg`/`rg.exe`: 0;
  - процессы `win-package-hub`, `rg`, `winget`: 0; слушатели порта 9222: 0;
  - `%TEMP%\win-package-hub-logs` — пустой каталог, удалён; `rg` в `PATH` —
    `C:\Users\Ivan\.cache\opencode\bin\ripgrep\...\rg.exe` (собственный ripgrep
    opencode, не от winget, не трогался).
- Временные данные smoke сохранены в `C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34\`
  (`data\` с `jobs.sqlite3`, `settings.json`, `logs\jobs\*.log`; JSON-результаты прогонов,
  скриншоты `after-a.png`, `installed-after-restart.png`, `uninstall-dialog.png`,
  `installed-after-uninstall.png`, `activity-history-install.png`,
  `activity-history-uninstall.png`, `final-history.png`, `stdout*.log`). Каталог можно
  удалить вручную.

## Ограничения

- UAC и `machine`-scope не проверялись (manual T4.4); использовался только `scope: user`,
  без админ-прав.
- Согласия источников/пакетов не проверялись: тестовому пакету они не потребовались.
- Проверялся единственный разрешённый пакет `BurntSushi.ripgrep.MSVC`; другие пакеты
  пользователя не затрагивались.
- Сценарий A выполнен одним прогоном; отмена пришлась на старт задачи (до появления
  прогресса «Загрузка»).
- Из-за backend-дефекта автообновление списков после `DataChanged(installed)` в одной
  сессии не подтверждено; фактическое состояние машины и UI сверялись после перезапуска
  приложения. Фронтенд-код не изменялся; контрольные проверки фронта запущены и прошли:
  `npm run typecheck`, `npm run lint`, `npm run test -- --run` (20 файлов, 186 тестов),
  `npm run build` (в составе сборки).

## Повторный прогон после T3.4a

Дата: 2026-12-31 (UTC-логи; локальное время UTC+3). Пункт плана T3.4a: устранить
устаревший `installed`/`upgrades` в долгоживущей COM-сессии и подтвердить автообновление
UI без перезапуска приложения.

### Причина дефекта и исправление

- **Что кэшировалось:** read-воркер `WingetClient` держит один `ComSession` с
  `PackageManager` и подключёнными каталогами (`crates/winget/src/com/session.rs`).
  `PackageCatalog` — снимок состояния на момент `Connect`: `installed()` и `upgrades()`
  используют закэшированный композитный `local_catalog` (`LocalCatalogs`), а
  `search`/`details` — закэшированные `search_catalog`/`scoped_search_catalogs`/
  `source_catalogs`, также коррелирующие с установленным состоянием. Первый же
  `installed()` при старте приложения подключал `local_catalog` (272 записи), и он
  оставался неизменным до конца жизни процесса. `reset_local_catalog()` в
  `com/mutate.rs` сбрасывал кэш только **мутационного** воркера (и только в
  retry-ветке `lookup_installed_version` после install/upgrade); read-воркер не
  сбрасывался никогда, а uninstall не вызывал сброс вообще. Поэтому ни `force: true` в
  runtime, ни ручное «Обновить» не помогали — устаревшим был именно снимок каталога в
  read-сессии, а не кэш runtime.
- **Исправление:** `crates/winget/src/com/mutate.rs` — `lookup_installed_version()`
  теперь сбрасывает `local_catalog` перед каждой попыткой чтения (исключает и возврат
  старой версии после upgrade). `crates/winget/src/client.rs` — воркер хранит сессию в
  `SessionSlot` (`Option<ComSession>`); после **любого** завершения мутации
  (`install`/`uninstall`/`upgrade`: успех, не-Success статус, ошибка, отмена)
  `run_mutation()` до возврата результата шлёт FIFO-команду сброса в мутационный и
  read-воркеры и дожидается её выполнения (`dispatch_reset`). Сброс роняет `ComSession`
  вместе с `PackageManager` и всеми каталогами; следующее чтение лениво активирует новый
  `PackageManager` и заново подключает каталоги. Ошибка сброса логируется
  (`tracing::warn`) и не подменяет результат мутации; ошибка повторной активации
  возвращается этому чтению, а следующее чтение пытается снова (сессия остаётся `None`).
- **Конкурентность/таймауты:** сброс — обычная команда в очереди воркера, поэтому он не
  теряется и не подвешивает очередь; если read-воркер в этот момент выполняет долгий
  поиск, сброс выполнится после него, а последующий refresh встанет в очередь уже после
  сброса. Возврат из `WingetProvider::install/uninstall/upgrade` (а значит и
  `DataChanged`-refresh runtime) происходит после завершения сброса. Ожидание сброса
  ограничено временем текущей read-операции; дедлоков нет (read- и mutate-воркеры не
  зависят друг от друга). `WingetProvider` не менялся.
- **Файлы:** `crates/winget/src/client.rs`, `crates/winget/src/com/mutate.rs`,
  `crates/winget/tests/live_mutations.rs` (новый gated live-тест
  `live_provider_installed_refreshes_after_mutations`), `docs/smoke-t3.4.md` (этот
  раздел). Runtime/desktop backend и фронтенд не менялись.

### Сборка и подготовка

- `npm run build` — OK (те же ассеты `index-DOadZMOn.css`, `index-B7uK6F07.js`, фронтенд
  не менялся); `npm run tauri -- build --debug --no-bundle` — OK,
  `target/debug/win-package-hub.exe` 23 710 720 байт, 31.12.2026 19:34:32.
- Запуск: `target/debug/win-package-hub.exe` с чистым
  `WPH_DATA_DIR=C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34a\data`,
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`, без
  `WPH_FAKE_PROVIDER`; pid 27 388, `runtime_mode="winget"`, провайдер
  `Windows Package Manager · Готов · 1.30.320`.
- До начала: `winget list --id BurntSushi.ripgrep.MSVC --exact` → не найден (код
  `-1978335212`), `list_installed(force:false)` → 272 записи без ripgrep.
- Артефакты прогона (скрипты CDP, JSON-результаты, скриншоты, логи, `data\`) сохранены в
  `C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34a\`.

### Gated live-тест провайдера

`crates/winget/tests/live_mutations.rs::live_provider_installed_refreshes_after_mutations`
(тот же `WingetProvider`/`WingetClient` без пересоздания; `WPH_TEST_WINGET=1`).
Второй полный прогон (все live-тесты `cargo test -p wingui-winget --tests -- --ignored
--nocapture`; суммарно 39,79 с):

| Шаг | Результат | Время |
|---|---|---|
| `installed()` до | 272 записи, пакета нет | 3 690 мс |
| `upgrades()` до | 33 записи, пакета нет | 2 991 мс |
| `install` (user, silent, agreements=true, version=None) | `Succeeded`, `installed_version=Some(16.0.0)` | 2 562 мс |
| `installed()` в том же провайдере | **273** записи; найден `BurntSushi.ripgrep.MSVC`, `RipGrep MSVC`, `16.0.0` | 3 541 мс |
| `upgrades()` | 33 записи; ripgrep не предлагается | 2 984 мс |
| `installed()` повторно после `upgrades()` | **273** записи; пакет на месте, `16.0.0` | 3 420 мс |
| `uninstall` | `Succeeded` | 250 мс |
| `installed()` в том же провайдере | **272** записи; пакета нет | 3 945 мс |
| `upgrades()` | 33 записи; ripgrep нет | 2 974 мс |
| `installed()` повторно после `upgrades()` | **272** записи; пакета нет | 3 404 мс |
| свежий `WingetClient::new().installed(0)` | **272** записи; пакета нет | 3 516 мс |
| `winget list --id … --exact` | пакет не найден, код `-1978335212` | — |
| `Packages`/`Links` | следов `BurntSushi`/`ripgrep`/`rg` нет | — |

В первом прогоне (40,14 с) — те же числа: install 2 913 мс, uninstall 239 мс,
272 → 273 → 272. Полный набор live-тестов после фикса: `live.rs` 1/1,
`live_mutations.rs` 2/2 (включая `live_export_returns_sources_and_packages`),
`live_provider.rs` 7/7.

### UI-smoke без перезапуска приложения

1. **Установка:** Discover → `ripgrep` (9 совпадений, 1 620 мс) →
   `BurntSushi.ripgrep.MSVC` (детали 165 мс, бейдж «Не установлен») → «Установить» →
   диалог (29 мс): версия `__latest__` (16.0.0), scope `user`, mode `silent`, чекбоксы
   `[false, false]` → подтверждение. Тост «Установлено» — **2 604 мс** от submit. Лог
   задачи: `winget install started` 16:35:05.051Z, `finished: status=Success
   installed_version=16.0.0` 16:35:07.621Z (сброс сессии выполнен до этой строки).
2. **Автообновление Discover (без перезапуска и без ручного обновления):** после
   `DataChanged(installed)` через **6 837 мс** после терминального тоста (9 441 мс от
   submit) бейдж в деталях сменился на «Установлено · 16.0.0», действие — «Удалить»; в
   строке результата появился бейдж «Установлено»
   (`R RipGrep MSVC winget Установлено BurntSushi.ripgrep.MSVC BurntSushi · 16.0.0`).
3. **«Установленные» после установки (без «Обновить»):** страница загрузилась за 206 мс,
   «Установлено: 273»; фильтр `ripgrep` — «Показано 1 из 273», строка `RipGrep MSVC ·
   BurntSushi.ripgrep.MSVC · BurntSushi · winget · 16.0.0 · Неизвестно · Удалить»; тоста
   «Список установленных пакетов обновлён» нет. IPC `list_installed(force:false)` → 273
   записи с пакетом за 10 мс (runtime-кэш уже обновлён).
4. **Удаление из открытой страницы «Установленные»:** поиск `ripgrep` → «Удалить» →
   диалог «Удаление пакета» (id, источник `winget`, версия 16.0.0, область «Неизвестно»,
   селектов нет) → подтверждение. Тост «Удалено» — **287 мс** от submit (фаза
   «Установка» на 235 мс — прежнее косметическое наблюдение). Лог задачи: `started`
   16:35:37.784Z, `finished: status=Success` 16:35:38.040Z.
5. **Автообновление открытой страницы «Установленные»:** через **7 195 мс** после
   терминального тоста (7 483 мс от submit) строка ripgrep исчезла, счётчик сменился на
   «Показано 0 из 272», пустое состояние «Ничего не найдено»; hash остался `#/installed`,
   ручное «Обновить» не нажималось.
6. **После удаления:** IPC `list_installed(force:false)` → 272 без ripgrep (10 мс),
   `list_upgrades(force:false)` → 33 без ripgrep. Discover → `ripgrep`: 9 совпадений,
   бейджи строки — только `["winget"]` (без «Установлено»), в деталях — «Не установлен»,
   действие — «Установить». «История»: `Install BurntSushi.ripgrep.MSVC · Выполнено ·
   31.12.2026, 19:35 · 2,6 с` и `Uninstall BurntSushi.ripgrep.MSVC · Выполнено ·
   31.12.2026, 19:35 · 258 мс`. Логи задач — в `data\logs\jobs\*.log` (891 и 716 байт,
   содержат все ожидаемые строки, включая `status=Success`).
7. **Задержка автообновления ~7 с** объясняется тем, что после сброса read-сессии
   `refresh_and_notify` заново подключает композитный локальный каталог и выполняет оба
   полных скана (`installed()` ~3,5–4 с, затем `upgrades()` ~3 с в том же воркере).
   Данные корректны; при необходимости задержку можно оптимизировать отдельно.

### Очистка и завершение приложения

- Приложение закрыто штатно через `CloseMainWindow` (pid 27 388); `exitcode.txt` = 0,
  stdout заканчивается строками `application is exiting; shutting down the runtime` и
  `runtime shutdown complete`, stderr пуст.
- После закрытия: процессов `win-package-hub`/`rg`/`winget` нет, слушатель порта 9222
  отсутствует; `winget list --id BurntSushi.ripgrep.MSVC --exact --disable-interactivity`
  → «Не найдены установленные пакеты…» (код `-1978335212`); в
  `%LOCALAPPDATA%\Microsoft\WinGet\Packages` и `...\Links` совпадений
  `ripgrep|BurntSushi|rg(.exe)` нет; пустой `%TEMP%\win-package-hub-logs` удалён.
- Временные артефакты оставлены в `C:\Users\Ivan\AppData\Local\Temp\win-package-hub-t34a\`:
  `data\` (jobs.sqlite3, settings.json, logs\jobs), `ready.json`, `b1-result.json`,
  `b4a-result.json`, `b4b-result.json`, `check-installed-273.json`,
  `check-after-uninstall.json`, скриншоты `installed-273.png`,
  `after-uninstall-discover.png`, `stdout.log`, `stderr.log`, `exitcode.txt`, скрипты.

### Проверки

- `cargo fmt --all -- --check` — OK.
- `cargo clippy -p wingui-winget --all-targets -- -D warnings` — OK;
  `cargo clippy --workspace --all-targets -- -D warnings` — OK (только прежние
  предупреждения манифеста о неиспользуемых workspace-зависимостях `anyhow`/
  `windows-core`).
- `cargo test -p wingui-winget` — 83 unit-теста + 1 doc-test прошли, live-тесты ignored.
- Gated live (`WPH_TEST_WINGET=1 cargo test -p wingui-winget --tests -- --ignored
  --nocapture`) — все прошли: `live` 1/1, `live_mutations` 2/2, `live_provider` 7/7.
- `cargo test --workspace --no-fail-fast` — все 39 тестовых бинарей/наборов зелёные,
  0 failed (включая desktop/runtime/helper/platform/testkit).
- Фронтенд не менялся; `npm run build` в составе desktop-сборки прошёл с теми же
  хешами ассетов, что и в T3.4.

### Остатки (вне объёма T3.4a)

- Косметические наблюдения T3.4 не исправлялись: английские префиксы `Install/Uninstall`
  в заголовках задач; подпись фазы «Установка» в инлайн-прогрессе uninstall; `log_path`
  для portable-пакета указывает на `%TEMP%\win-package-hub-logs\<job-id>.log`, который winget не
  создаёт.
- `upgrade` использует тот же сброс в `WingetClient::run_mutation`, но реальный
  upgrade-сценарий (установка старой версии → обновление) в T3.4a не гонялся: на
  последней версии проверен только `NoApplicableUpgrade` в T0.3; для T4.4/VM имеет
  смысл добавить gated live-проверку upgrade → `installed()`/`upgrades()`.
- Автообновление после мутации занимает ~6,8–7,2 с (переподключение каталога + полный
  скан installed/upgrades); при желании можно оптимизировать в T6/производительности.
