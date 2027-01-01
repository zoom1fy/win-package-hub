# Релизный процесс win-package-hub

Автоматизация живёт в `.github/workflows/` и `scripts/release/`. Никаких внешних действий (release-please и т.п.) не требуется — только стандартные GitHub Actions и Python-скрипты из репозитория.

## Схема

```
feature PR ──► CI (frontend + rust-windows) ──► merge в main
                                                │
                     push в main ──► Release Prepare (авто)
                                      │  Conventional Commits с прошлого тега
                                      │  → release/vX.Y.Z + CHANGELOG.md + PR
                                      ▼
                              Release PR (review, CI)
                                      │ merge (тег и релиз НЕ создаются автоматически)
                                      ▼
                   Явное решение о выпуске (вручную):
                     • Actions → «Release» с тегом vX.Y.Z (или без тега — возьмёт версию из Cargo.toml), или
                     • Actions → «Release Tag» (создаст тег vX.Y.Z из Cargo.toml и вызовет Release), или
                     • git push origin vX.Y.Z
                                      │
                                      ▼
                       Release: сборка → win-package-hub-X.Y.Z-windows-x64.zip
                                + SHA256SUMS.txt → GitHub Release
```

- **Автоматической публикации релизов нет:** push в `main` и успешный CI не создают тег и не запускают Release. Публикация происходит только по явному ручному действию.
- Если версия в `Cargo.toml` ещё не помечена тегом, `Release Prepare` в авто-режиме ничего не делает (защита от повторного PR после merge release PR). После merge release PR создайте тег/релиз вручную; для первого запуска авто-подготовки версия `0.1.0` должна быть помечена тегом `v0.1.0` (или запускайте `Release Prepare` вручную с `bump`/`version` — ручной запуск это ограничение игнорирует).
- Если с последнего тега нет `feat`/`fix`/`perf`/breaking-коммитов, авто-режим тоже пропускает подготовку.

## Workflows

| Файл | Триггеры | Что делает |
|---|---|---|
| `.github/workflows/ci.yml` | `push` в `main`, `pull_request`, `workflow_dispatch` | `frontend` (Ubuntu): `npm ci`, typecheck, lint, Vitest, build, тесты релизных скриптов. `rust-windows` (Windows): fmt, clippy `-D warnings`, `cargo test --workspace`. `build-windows` (Windows, только не-PR): `tauri build --no-bundle`, `cargo build --release -p wingui-helper`, проверка наличия `win-package-hub.exe`, `win-package-hub-helper.exe`, WinMD |
| `.github/workflows/release-prepare.yml` | `push` в `main`, `workflow_dispatch` | Запускает `scripts/release/prepare_release.py`: бампит версию во всех файлах, дописывает `CHANGELOG.md`, пушит `release/vX.Y.Z` и открывает/обновляет PR (старые открытые `release/v*` PR закрывает как superseded) |
| `.github/workflows/release-tag.yml` | только `workflow_dispatch` (вручную) | Читает версию из `Cargo.toml`; если тега `vX.Y.Z` нет — создаёт аннотированный тег и пушит; затем вызывает `Release` как reusable workflow. Автоматически после CI не запускается |
| `.github/workflows/release.yml` | `push` тегов `v*`, `workflow_dispatch`, `workflow_call` | Собирает release-версию `win-package-hub.exe` (embedded frontend) и `win-package-hub-helper.exe`, проверяет совпадение версий в манифестах, извлекает release notes из `CHANGELOG.md`, пакует `win-package-hub-X.Y.Z-windows-x64.zip` (exe, helper, WinMD, README, CHANGELOG; artifact `win-package-hub-windows-x64`, release notes artifact `win-package-hub-release-notes`, заголовок релиза `win-package-hub vX.Y.Z`) и `SHA256SUMS.txt`, создаёт/обновляет GitHub Release |

`.github/dependabot.yml` добавляет еженедельные PR для Cargo, npm (`apps/desktop`) и GitHub Actions.

## Версионирование

- Источник истины — `[workspace.package].version` в корневом `Cargo.toml`.
- `scripts/release/prepare_release.py` синхронно обновляет:
  - `Cargo.toml` (`[workspace.package].version`);
  - `Cargo.lock` (только пакеты — участники workspace, внешние зависимости не трогаются);
  - `apps/desktop/src-tauri/tauri.conf.json`;
  - `apps/desktop/package.json`;
  - `apps/desktop/package-lock.json` (корневая запись и `packages[""]`);
  - `CHANGELOG.md` (новая секция сверху).
- Формат версии — `X.Y.Z`, тег — `vX.Y.Z`. Теги с суффиксом (`v0.2.0-rc.1`) можно пушить вручную — `Release` соберёт их как pre-release.

### Conventional Commits → версия

| Коммит | Бампинг (auto) |
|---|---|
| `feat: ...` / `feat(scope): ...` | `minor` |
| `fix: ...`, `perf: ...` | `patch` |
| `feat!: ...` или футер `BREAKING CHANGE:` | `major` (при `0.x` — `minor`) |
| `docs`, `chore`, `ci`, `test`, `style`, `build`, не-conventional | не триггерят релиз, в CHANGELOG не попадают |
| `chore(release): vX.Y.Z` | игнорируется |

В CHANGELOG попадают `Breaking Changes`, `Features`, `Bug Fixes`, `Performance`, `Refactoring`; если изменений нет (ручной forced bump) — строка «Maintenance release.».

## Ручные сценарии

```bash
# 1. Обычный авто-PR (или дождаться автоматического на push в main)
gh workflow run "Release Prepare" --ref main

# 2. Принудительный бамп / явная версия / сухой прогон
gh workflow run "Release Prepare" --ref main -f bump=minor
gh workflow run "Release Prepare" --ref main -f version=1.0.0
gh workflow run "Release Prepare" --ref main -f dry_run=true

# 3. Собрать релиз вручную по существующему тегу
gh workflow run "Release" --ref main -f tag=v0.2.0
gh workflow run "Release" --ref main -f tag=v0.2.0 -f draft=true

# 4. Собрать релиз из текущего выбранного ref, если его версия ещё не тегирована
gh workflow run "Release" --ref main -f draft=true

# 5. Обычный git-тег (альтернатива Release Tag)
git tag -a v0.2.0 -m "win-package-hub v0.2.0"
git push origin v0.2.0   # запустит Release (push: tags)
```

Локальная проверка скриптов:

```powershell
python -m unittest discover -s scripts/release/tests -v
python scripts/release/prepare_release.py --bump auto --dry-run
# без побочных эффектов в git, но с изменением файлов:
python scripts/release/prepare_release.py --bump patch --no-git
python scripts/release/extract_notes.py --version 0.1.0 --output release-notes.md
```

`prepare_release.py` для PR использует `gh` CLI и переменные `GH_TOKEN`, `GITHUB_OUTPUT`/`GITHUB_STEP_SUMMARY` (в Actions задаются автоматически). Для локального `--no-git` достаточно Python 3.11+.

## Артефакты релиза

`win-package-hub-<version>-windows-x64.zip`:

- `win-package-hub.exe` — Tauri-приложение (embedded frontend);
- `win-package-hub-helper.exe` — elevated helper (манифест `requireAdministrator`);
- `Microsoft.Management.Deployment.winmd` — обязателен рядом с обоими exe для COM-маршалинга winget;
- `README.md`, `CHANGELOG.md`.

Плюс `SHA256SUMS.txt` (sha256 zip-архива). Всё загружается в GitHub Release; повторный запуск использует `--clobber` и обновляет ассеты.

## Необходимые настройки репозитория

1. **Actions → General**:
   - Workflow permissions: *Read and write permissions* (или оставить default, workflow-файлы уже запрашивают `contents: write` / `pull-requests: write` job-level permissions);
   - включить **Allow GitHub Actions to create and approve pull requests** — иначе `gh pr create` с `GITHUB_TOKEN` не сможет открыть release PR.
2. **Секрет `RELEASE_PR_TOKEN` (рекомендуется)** — fine-grained PAT или токен GitHub App с правами `contents: write`, `pull-requests: write` на этот репозиторий. Зачем: PR и push, выполненные со стандартным `GITHUB_TOKEN`, **не запускают** workflow `pull_request`, поэтому CI на release PR не стартует автоматически. С PAT CI на PR работает как обычно; без него PR создастся, но CI нужно запустить вручную/дождаться мержа. Workflow использует `secrets.RELEASE_PR_TOKEN || secrets.GITHUB_TOKEN`, так что секрет опционален для базовой работы.
3. **Branch protection для `main`**: требуйте зелёный `CI` (`Frontend (typecheck, lint, tests, build)`, `Rust (fmt, clippy, tests)`), запретите force-push. CI не запускает публикацию релиза автоматически.
4. **Первая публикация (вручную)**: запушьте репозиторий в `main` с версией `0.1.0` в `Cargo.toml` и `CHANGELOG.md` (секция `## [0.1.0]`). Когда решите выпустить релиз — запустите вручную `gh workflow run "Release" --ref main -f tag=v0.1.0` (или `gh workflow run "Release Tag" --ref main`). Автоматически ничего не тегируется и не публикуется. `Release Prepare` на первом push ничего не откроет, потому что версия ещё не тегирована; после появления тега `vX.Y.Z` авто-подготовка следующего релиза работает по push в `main`.
5. **Секреты подписи (пока не подключены)**:
   - `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` уже прокидываются в шаг сборки desktop — начнут действовать после подключения `tauri-plugin-updater` (обновление подписи/манифеста).
   - Authenticode-подпись `win-package-hub.exe` и `win-package-hub-helper.exe`: добавьте шаг `signtool sign ...` в `release.yml` перед `Stage package` (потребуются секреты сертификата, например `WINDOWS_CERTIFICATE_BASE64` / `WINDOWS_CERTIFICATE_PASSWORD`). Сейчас релизы **неподписанные**.
   - AUMID/ярлык для Windows-уведомлений появится вместе с установщиком (T6.1): portable-запуск может не показывать тосты ОС.

## Ограничения и заметки

- `build-windows` в CI пропускается на `pull_request` (чтобы не тратить время), но выполняется на push в `main`; release-сборка всегда собирает заново.
- Бинарники в релизе собираются подписанными только после добавления шагов подписи; WinMD обязателен в архиве — без него `win-package-hub.exe`/`win-package-hub-helper.exe` не смогут активировать COM-классы winget (`0x80073D54`).
- NSIS-установщик (T6.1) пока не собирается (`bundle.active=false` в `tauri.conf.json`); когда будет включён, добавьте в `release.yml` шаг `npm run tauri -- build` с бандлом и приложите installer к релизу.
- Закрытые/устаревшие `release/v*` PR автоматически закрываются скриптом при создании нового.
