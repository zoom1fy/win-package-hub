# win-package-hub

Визуальная оболочка для **winget** на Windows: Tauri 2 + React/TypeScript + Rust.  
Ядро не зависит от UI и пакетного менеджера: winget скрыт за трейтом `PackageProvider`, что оставляет место для других провайдеров (scoop, choco) в будущем.

> Внутренние имена Rust-крейтов и библиотек исторически остаются `wingui-*` (`wingui-core`, `wingui-runtime`, `wingui-winget`, `wingui-helper-proto`, `wingui-platform-win`, `wingui-testkit`, `wingui-desktop`, `wingui-helper`); пользовательские бинарники, данные, логи и релизные артефакты называются `win-package-hub*`.

## Возможности (0.1.0)

- **Поиск и детали** пакетов через COM API winget (без парсинга локализованного CLI), фильтр по источнику (`winget`, `msstore`, все).
- **Установленные** пакеты, которыми управляет winget (записи реестра Add/Remove Programs вроде Steam-игр и плагинов, не связанные с winget, скрыты), **обновления** (точечные и батч «Обновить всё»).
- **Установка / удаление / обновление** с прогрессом, отменой, логом задачи, историей и тостами.
- **Повышение прав**: machine-scope операции идут через отдельный `win-package-hub-helper.exe` с UAC, проверкой SID клиента и баннером восстановления при потере связи.
- **Трей**, сворачивание по закрытию, single-instance, подтверждение выхода при активных задачах, уведомления Windows о завершении операций.
- **Диагностика**: файловые логи, экспорт диагностики, retention истории и логов, отчёт об ошибках фронтенда.

Подробности: [архитектура](docs/architecture.md), [план и статусы](docs/implementation-plan.md), [IPC-контракт](docs/ipc.md), [релизный процесс](docs/releasing.md), [CHANGELOG](CHANGELOG.md).

## Требования

- Windows 10 22H2 / Windows 11 x64 с **App Installer (winget)** и WebView2 Runtime.
- Для сборки: Rust (stable, MSVC), Node.js 22+, npm, Visual Studio Build Tools (C++).
- WinMD `Microsoft.Management.Deployment.winmd` уже лежит в `crates/winget/third_party/` и копируется рядом с `win-package-hub.exe`/`win-package-hub-helper.exe` скриптами сборки.

## Быстрый старт

```powershell
cd apps\desktop
npm install
npm run build:debug                           # = tauri build --debug --no-bundle → target\debug\win-package-hub.exe
cd ..\..
cargo build -p wingui-helper                  # → target\debug\win-package-hub-helper.exe (нужен для machine-scope)
.\target\debug\win-package-hub.exe            # реальный winget по умолчанию
```

> Важно: не запускайте exe, собранный обычным `cargo build -p wingui-desktop` / `cargo build --workspace`:
> такая debug-сборка Tauri открывает `devUrl` (`http://127.0.0.1:1420`) и без запущенного Vite показывает
> «Не удаётся открыть эту страницу». Для standalone-запуска используйте `npm run build:debug`
> (или `npm run tauri dev` для разработки с Vite).

Демо-режим без реального winget:

```powershell
$env:WPH_FAKE_PROVIDER = "1"
.\target\debug\win-package-hub.exe
```

### Release-сборка (portable, без установщика)

```powershell
cd apps\desktop
npm run build:release                         # = tauri build --no-bundle → target\release\win-package-hub.exe
cd ..\..
cargo build --release -p wingui-helper --locked
.\target\release\win-package-hub.exe
```

Рядом с exe в `target\release\` должны лежать `win-package-hub-helper.exe` и
`Microsoft.Management.Deployment.winmd`. NSIS-установщик пока не настроен (`bundle.active=false`),
поэтому локальный «релиз» — это оптимизированный portable-exe; опубликовать GitHub Release можно
только вручную через workflow `Release` (см. `docs/releasing.md`).

Переменные окружения: `WPH_FAKE_PROVIDER` (демо-провайдер), `WPH_DATA_DIR` (каталог данных,
по умолчанию `%LOCALAPPDATA%\com.winpackagehub.desktop`), `WPH_LOG` (фильтр tracing),
`WPH_HELPER_PATH` (явный путь к `win-package-hub-helper.exe`).

Dev-режим с Vite: `npm run tauri dev` (Vite слушает `127.0.0.1:1420`).

## Тесты и проверки

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast

cd apps\desktop
npm run typecheck; npm run lint; npm run test -- --run; npm run build

# тесты релизных скриптов
python -m unittest discover -s scripts/release/tests -v
```

Gated live-тесты против реального winget (по умолчанию `ignored`, требуют установленный winget и меняют машину только в тестах мутаций с обязательной очисткой):

```powershell
$env:WPH_TEST_WINGET = "1"
cargo test -p wingui-winget --test live_provider -- --ignored --nocapture
cargo test -p wingui-runtime --test winget_live -- --ignored --nocapture
cargo test -p wingui-winget --test live_mutations -- --ignored --nocapture   # ставит и удаляет BurntSushi.ripgrep.MSVC
```

## Структура репозитория

```
crates/
  core/          доменные модели, PackageProvider, ошибки, OpCtx
  winget/        COM-привязки, WingetProvider, CLI pin/export
  runtime/       AppService, очередь, события, кэши, настройки, SQLite, логи, ElevationBroker
  helper-proto/  протокол named pipe для helper'а
  platform-win/  Win32: pipes, DACL/SID, Job Objects, запуск elevated-процесса
  testkit/       FakeProvider и тестовые утилиты
apps/
  desktop/       Tauri 2 backend + React/TypeScript UI
  elevated-helper/ win-package-hub-helper.exe (requireAdministrator)
  winget-poc/    CLI для отладки COM-доступа
scripts/release/ Python-скрипты подготовки релиза и извлечения release notes
.github/workflows/ CI, Release Prepare, Release Tag, Release
docs/            архитектура, план, IPC, отчёты smoke/PoC, скриншоты
```

Имена каталогов/крейтов `wingui-*` — внутренние; бинарники приложения и helper'а, каталог
данных, логи и релизные архивы используют имя `win-package-hub`.

## Релизы

Релизный цикл автоматизирован через GitHub Actions: Conventional Commits → авто-PR с бампом версии и `CHANGELOG.md` → после мержа и зелёного CI создаётся тег `vX.Y.Z` → собирается Windows-архив и публикуется GitHub Release с `SHA256SUMS.txt`.  
Полное описание, ручные сценарии и необходимые секреты — в [docs/releasing.md](docs/releasing.md).

## Известные ограничения

- Реальный UAC-сценарий (подтверждение/отклонение, standard user) требует ручной проверки на установленной сборке.
- NSIS-установщик, подпись кода (Authenticode) и AUMID для тостов пока не настроены; релиз публикуется как portable zip.
- Управление источниками только для чтения; добавление/удаление/обновление источников, согласия, pin/export/import UI, updater и полная английская локализация — в следующих версиях.
