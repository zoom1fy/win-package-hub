# AGENTS.md — правила работы в репозитории `win-package-hub`

## Что это

`win-package-hub` (репозиторий исторически называется `wingui`) — визуальная оболочка для
winget на Windows: Tauri 2 (React + TypeScript) + Rust-ядро.
Целевая архитектура: `docs/architecture.md`. План реализации: `docs/implementation-plan.md`.

## Границы

- Работаем только внутри `C:\Users\Ivan\Desktop\wingui`.
- Не трогаем чужие файлы на Desktop и за пределами репозитория.
- Windows-окружение: обычные права (medium IL). UAC-диалоги автоматизировать нельзя —
  задачи, требующие подтверждения UAC, помечаются как manual и не блокируют остальные.
- `winget install/uninstall/upgrade` на реальной машине — только в задачах, где это явно
  разрешено, только для заранее выбранного безопасного тестового пакета и с последующим
  удалением/восстановлением состояния.
- Секреты, токены, подписи в репозиторий не коммитим.

## Технические правила

- Rust: edition 2021, workspace. Внутренние имена крейтов сохранены исторически:
  `wingui-core`, `wingui-runtime`, `wingui-winget`, `wingui-helper-proto`,
  `wingui-platform-win`, `wingui-testkit`, `wingui-desktop`, `wingui-helper`.
  Пользовательские бинари: `win-package-hub` (Tauri), `win-package-hub-helper`, `winget-poc`.
- `core` не зависит от IO, Tauri, Windows API. `runtime` не знает деталей COM и React.
  `apps/desktop/src-tauri` — тонкий адаптер (DTO, команды, события).
- Ошибки: типизированные (`ProviderError`, `AppError`), в IPC — `ApiError { code, message,
  retryable, details }`. UI не парсит тексты ошибок.
- Tauri: фронтенд не получает shell/fs-доступ; никаких произвольных путей из WebView;
  диалоги файлов — на стороне Rust. CSP жёсткий.
- Генерённые COM-привязки не редактируем руками; фиксируем версию исходного WinMD/IDL.
- Никаких `unwrap()`/`expect()` в продовых путях без обоснования; в тестах допустимо.
- Даты/время — UTC; id задач — UUID v7.

## Проверки перед сдачей задачи

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# для фронтенда (apps/desktop):
npm run typecheck
npm run lint
npm run test -- --run
npm run build
```

Если команда неприменима (крейт ещё не создан) — фиксируй это в отчёте.

## Формат отчёта субагента

1. Что сделано (файлы).
2. Какие команды проверки запущены и их результат (кратко).
3. Отклонения от задания/открытые вопросы.
4. Что осталось для следующих задач.

## План и статусы

- Статусы в `docs/implementation-plan.md` обновляет оркестратор после проверки, не субагент.
- Один пункт плана = один субагент = отдельная проверка оркестратором.
