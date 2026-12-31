# PoC протокола и транспорта elevated helper (T0.4)

Документ фиксирует результат T0.4: протокол `wingui-helper-proto`, named-pipe транспорт
и Win32-обёртки в `wingui-platform-win`, минимальный сервер `wingui-helper.exe` с
манифестом `requireAdministrator`. Всё проверено **без elevation** (in-process тесты);
реальный запуск через UAC — ручной шаг (T4.4), в T0.4 он не выполнялся.

## Состав

| Компонент | Где | Назначение |
|---|---|---|
| `wingui-helper-proto` | `crates/helper-proto/**` | wire-DTO, кодек кадров, handshake, nonce |
| `wingui-platform-win` | `crates/platform-win/**` | named pipe server/client, Job Object, `ShellExecuteExW runas`, SID/ elevation |
| `wingui-helper` (`wingui-helper.exe`) | `apps/elevated-helper/**` | минимальный сервер: handshake, Ping/Pong, Shutdown, `not_implemented` для мутаций, манифест |
| этот документ | `docs/poc-helper.md` | протокол, запуск, ограничения |

`helper-proto` самодостаточен и не зависит от `wingui-core`: wire-DTO собраны из простых
типов, `Uuid` и `serde_json::Value`. Маппинг доменных типов `core` ↔ wire-DTO появится в
T4.1/T4.2.

Зависимости: Win32 API вызывается через `windows` 0.61 (workspace-версия, features
`Win32_Foundation`, `Win32_Security`, `Win32_Security_Authorization`,
`Win32_System_JobObjects`, `Win32_System_Registry`, `Win32_System_Threading`,
`Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging`); named pipes — `tokio 1.x`
(`net`, `io-util`, `time`); nonce — `getrandom 0.3`; манифест — `embed-resource 3`
(build-dependency только у `wingui-helper`).

## Модель доверия и handshake

```
wingui.exe (medium IL)                                  wingui-helper.exe (high IL)
  generate_nonce() -> 32 random bytes hex (64 chars)
  ShellExecuteExW(runas, --pipe-name, --nonce, --app-version)
        │  UAC prompt (пользователь подтверждает)
        └──────────────────────────────────────────────► bind \\.\pipe\<name>
  PipeClient::connect(pipe_name, timeout)                   accept()
        │
        │  ClientMsg::Hello { protocol, app_version, nonce }  (обязательный первый кадр)
        ├──────────────────────────────────────────────────► validate_hello_with_winget(...)
        │                                                       protocol == PROTOCOL_VERSION
        │                                                       nonce == expected (constant-time)
        │                                                       app_version == helper app_version
        │  ServerMsg::HelloAck(HelloAck { protocol, helper_version, winget_version })
        ◄──────────────────────────────────────────────────┤  (при ошибке: Error + закрытие)
        │
        │  Ping / Install / Uninstall / Upgrade / Cancel / Shutdown
        ├──────────────────────────────────────────────────►
        │  Pong / Accepted / Progress / LogChunk / Finished / Error
        ◄──────────────────────────────────────────────────┤
```

Правила `validate_hello` (`crates/helper-proto/src/handshake.rs`):

1. `hello.protocol == helper_protocol` (helper передаёт `PROTOCOL_VERSION = 1`).
2. `expected_nonce` непустой, `hello.nonce` совпадает с ним побайтно. Сравнение
   constant-time (без раннего выхода), чтобы не светить префикс nonce по таймингу.
   Проверка nonce идёт **до** проверки версии: неаутентифицированный клиент не узнаёт,
   какая версия ожидается.
3. `hello.app_version == helper_app_version` — **точное совпадение**, без префиксов и
   semver-диапазонов. Helper и клиент поставляются вместе; любое расхождение означает
   несовместимую пару «старый клиент/новый helper» или наоборот. `HELPER_VERSION` —
   `CARGO_PKG_VERSION` сборки helper'а.

`validate_hello(...) -> Result<HelloAck, HandshakeError>` возвращает `HelloAck` с
`winget_version = None`; `validate_hello_with_winget(..., winget_version)` заполняет его
версией провайдера (в spike провайдер не подключён, поэтому `None`).

Ошибки handshake и их стабильные коды (`HandshakeError::code()`), которые helper кладёт в
`ServerMsg::Error { job_id: None, error }` перед закрытием соединения:

| Вариант | `code` | Когда |
|---|---|---|
| `ProtocolMismatch { client, helper }` | `protocol_mismatch` | разные версии протокола |
| `BadNonce` | `bad_nonce` | nonce пустой/не совпал (или ожидаемый nonce пуст) |
| `VersionMismatch { client, helper }` | `version_mismatch` | `app_version` не совпал точно |

Nonce: `generate_nonce() -> String` — 32 случайных байта из ОС CSPRNG (`getrandom`),
64 hex-символа в нижнем регистре. `is_valid_nonce` проверяет формат (64 hex);
`try_generate_nonce() -> Result<String, getrandom::Error>` — fallible-вариант.
Nonce передаётся helper'у аргументом `--nonce` и живёт только на время запуска.

## Формат кадров

- Заголовок: `u32` big-endian — длина тела в байтах.
- Тело: ровно `length` байт UTF-8 JSON.
- Максимум тела: `MAX_FRAME_LEN = 1_048_576` (1 МиБ).
- При чтении длина проверяется **до** выделения буфера и чтения тела: заголовок с
  `len > MAX_FRAME_LEN` сразу даёт `FrameError::TooLarge { len, max }` (защита от OOM).
- Нулевая длина — ошибка (`FrameError::InvalidJson`), тело не читается.
- EOF на заголовке или внутри тела — `FrameError::UnexpectedEof`.
- После `TooLarge` (и после таймаута чтения) поток рассинхронизирован — соединение нужно
  закрывать, а не читать следующий кадр.
- `write_frame` проверяет длину сериализованного тела и тоже возвращает `TooLarge` при
  превышении лимита. Ошибка сериализации отображается в `FrameError::Io` с
  `ErrorKind::InvalidData`.

Кодек (`crates/helper-proto/src/codec.rs`): `write_frame`, `read_frame` и варианты
`write_frame_with_limit`, `read_frame_with_limit` поверх `tokio::io::{AsyncRead, AsyncWrite}`.
`platform-win` использует их в `PipeConnection::send_frame/recv_frame` и
`PipeClient::send_frame/recv_frame` с лимитом по умолчанию.

JSON-представление: перечисления — internally tagged объекты с полем `"type"` в
`snake_case`; `Scope` и `InstallMode` — строки `snake_case`.

Примеры:

```json
{"type":"hello","protocol":1,"app_version":"0.1.0","nonce":"<64 hex>"}
{"type":"hello_ack","protocol":1,"helper_version":"0.1.0","winget_version":null}
{"type":"ping"}
{"type":"pong"}
{"type":"install","job_id":"...","spec":{"provider":"winget","id":"7zip.7zip","source":"winget","version":null,"scope":"machine","mode":"silent","install_location":null,"accept_package_agreements":true,"skip_dependencies":false}}
{"type":"error","job_id":"...","error":{"code":"not_implemented","message":"mutations are wired in T4.1","retryable":false,"details":null}}
```

### Сообщения (`crates/helper-proto/src/message.rs`)

`ClientMsg`:

| Вариант | Поля |
|---|---|
| `Hello(ClientHello)` | `protocol: u32`, `app_version: String`, `nonce: String` |
| `Install` | `job_id: Uuid`, `spec: OpSpec` |
| `Uninstall` | `job_id: Uuid`, `spec: OpSpec` |
| `Upgrade` | `job_id: Uuid`, `spec: OpSpec` |
| `Cancel` | `job_id: Uuid` |
| `Ping` | — |
| `Shutdown` | — |

`ServerMsg`:

| Вариант | Поля |
|---|---|
| `HelloAck(HelloAck)` | `protocol: u32`, `helper_version: String`, `winget_version: Option<String>` |
| `Accepted` | `job_id: Uuid` |
| `Progress` | `job_id: Uuid`, `event: ProgressEvent` |
| `LogChunk` | `job_id: Uuid`, `seq: u64`, `lines: Vec<String>` |
| `Finished` | `job_id: Uuid`, `outcome: OpOutcome` |
| `Pong` | — |
| `Error` | `job_id: Option<Uuid>` (может отсутствовать в JSON), `error: HelperError` |

`OpSpec` (wire-DTO запроса мутации): `provider`, `id`, `source: Option<String>`,
`version: Option<String>`, `scope: Scope`, `mode: InstallMode`,
`install_location: Option<String>`, `accept_package_agreements: bool`,
`skip_dependencies: bool`. `Scope`: `user | machine | any | default | unknown`;
`InstallMode`: `default | silent | interactive`. Опциональные поля при десериализации
по умолчанию `None`; булевы флаги обязательны (согласие `accept_package_agreements`
всегда явное).

`ProgressEvent` (tag `type`): `phase { phase: String }`,
`download { bytes: u64, total: Option<u64>, fraction: Option<f64> }`,
`install { fraction: Option<f64> }`, `message { text: String }`.

`OpOutcome`: `installed_version: Option<String>`, `reboot_required: bool`,
`already_satisfied: bool`, `message: Option<String>`.

`HelperError`: `code: String` (стабильный машинный код), `message: String` (для логов,
UI его не парсит), `retryable: bool`, `details: Option<serde_json::Value>`.

## Имена pipe

- Полный путь: `\\.\pipe\<name>`; префикс — `PIPE_NAME_PREFIX = r"\\.\pipe\"`.
- Имя по умолчанию (без префикса): `DEFAULT_PIPE_NAME = "wingui-helper"`.
- Tokio (`tokio::net::windows::named_pipe`) передаёт имя в `CreateNamedPipeW`/`CreateFileW`
  как есть и **требует полный путь** `\\.\pipe\<name>` (примеры Tokio используют именно
  его). `wingui_platform_win::pipe::resolve_pipe_path` принимает и короткое имя, и полный
  путь и нормализует к полному; `PipeServer::bind`/`PipeClient::connect` принимают обе
  формы. `<name>` непустое, ≤ 200 символов, без управляющих символов и `\`/`/`.
- Сервер создаёт первый экземпляр с `FILE_FLAG_FIRST_PIPE_INSTANCE` (второй сервер на том
  же имени получит ошибку ОС) и держит один ожидающий экземпляр постоянно: после
  `accept()` следующий экземпляр создаётся до возврата соединения, поэтому
  переподключение клиента не ловит `ERROR_FILE_NOT_FOUND`.
- Для реального запуска T4.2 должен генерировать уникальное имя на запуск (например,
  `wingui-helper-<pid>-<random>`), чтобы исключить столкновение с другим экземпляром.

## Аргументы `wingui-helper.exe`

```
wingui-helper --pipe-name <name> --nonce <64 hex chars> --app-version <version> [--idle-timeout-sec <seconds>]
```

| Аргумент | Обязателен | Описание |
|---|---|---|
| `--pipe-name <name>` | да | короткое имя или полный путь `\\.\pipe\<name>` |
| `--nonce <hex>` | да | 64 hex-символа (32 случайных байта) |
| `--app-version <ver>` | да | ожидаемая версия клиента; helper отвечает ею же в `HelloAck.helper_version` |
| `--idle-timeout-sec <N>` | нет | 1..=86400, по умолчанию 600 (10 мин) |
| `--help`, `-h` | нет | печатает usage и выходит с кодом 0 |

Поддерживаются формы `--flag value` и `--flag=value`. Повтор аргумента, неизвестный
аргумент, пустое значение, неверный nonce/имя pipe/таймаут — ошибка конфигурации.

Коды выхода: `0` — `Shutdown` от клиента, idle-таймаут или внешний останов (Ctrl+C);
`1` — фатальная ошибка pipe (bind/accept); `2` — ошибка аргументов.

Логи — в stderr с префиксом `[wingui-helper]` (в T4.1 — файл в
`%PROGRAMDATA%\wingui\logs\helper.log`).

## Поведение серверного цикла (spike)

`wingui_helper::run_server(config, shutdown)`:

1. `PipeServer::bind(&config.pipe_name)`.
2. `accept()` с таймаутом `idle_timeout`; если клиент не подключился — выход
   `ServerExit::IdleTimeout`. Параллельно слушается внешний `shutdown` future
   (`ServerExit::ExternalShutdown`).
3. Первый кадр обязан быть `Hello` (таймаут ожидания — `min(idle_timeout, 10 с)`):
   - не `Hello` → `Error { job_id: None, error: code "handshake_required" }`, закрытие
     соединения;
   - `validate_hello_with_winget` вернул ошибку → `Error { job_id: None, error }` с кодом
     `protocol_mismatch` / `version_mismatch` / `bad_nonce`, закрытие соединения;
   - битый/слишком большой кадр → `Error` с кодом `invalid_frame`, закрытие;
   - успех → `ServerMsg::HelloAck(ack)`.
4. Аутентифицированная фаза (таймаут ожидания каждого кадра — `idle_timeout`):
   - `Ping` → `Pong`;
   - `Shutdown` → сервер завершается с `ServerExit::Shutdown` (ответ не отправляется);
   - `Install` / `Uninstall` / `Upgrade` / `Cancel` → `Error { job_id: Some(job_id),
     error: { code: "not_implemented", message: "mutations are wired in T4.1",
     retryable: false, details: null } }` (соединение остаётся открытым);
   - повторный `Hello` → `Error { job_id: None, error: code "unexpected_message" }`;
   - битый/слишком большой кадр → `Error(invalid_frame)`, закрытие;
   - обрыв клиента (EOF/IO-ошибка) → закрытие соединения, сервер снова ждёт следующего
     клиента (таймер простоя начинается заново);
   - молчание дольше `idle_timeout` → закрытие соединения и выход
     `ServerExit::IdleTimeout`.
5. Любая ошибка отдельного соединения не роняет сервер: она логируется, соединение
   закрывается, цикл возвращается к `accept()`.

`main.rs` — тонкий: парсит аргументы, поднимает Tokio runtime, вызывает
`run_server(config, shutdown_signal())`, переводит результат в код выхода. Ctrl+C в
подключённой консоли даёт `ExternalShutdown`.

## Ограничения spike и что переносится в T4.1+

- **DACL pipe.** В spike pipe создаётся с дефолтным security descriptor
  `CreateNamedPipeW` (дефолтный DACL токена процесса: в тестах — текущий пользователь без
  elevation, у elevated helper'а — администратор). Явный DACL «интерактивный
  пользователь + Administrators + SYSTEM» не задаётся. В T4.1 первый экземпляр нужно
  создавать через `ServerOptions::create_with_security_attributes_raw` с
  `SECURITY_ATTRIBUTES`/DACL (место помечено `TODO(T4.1)` в `PipeServer::bind_with_limit`).
- **Impersonation и проверка клиента.** `ImpersonateNamedPipeClient` + `OpenThreadToken` +
  проверка SID/целостности, проверка PID/подписи `wingui.exe` не реализованы. Вспомогательные
  примитивы для этого уже есть: `wingui_platform_win::security::{current_user_sid_string,
  is_process_elevated}`. Единственная защита spike — 256-битный nonce, переданный через
  командную строку.
- **Реальные мутации.** `Install`/`Uninstall`/`Upgrade`/`Cancel` возвращают
  `not_implemented`; `Accepted`/`Progress`/`LogChunk`/`Finished` определены в протоколе,
  но сервер их пока не отправляет. Подключение `WingetProvider` — T4.1/T4.2.
- **`winget_version` в `HelloAck`** всегда `null` (провайдер не подключён). В T4.1
  заполняется через `validate_hello_with_winget(..., Some(version))`.
- **Логи** только в stderr; файловый лог в `%PROGRAMDATA%\wingui\logs\helper.log` — T4.1.
- **Heartbeat, несколько одновременных job'ов, отмена, Job Object для дочерних
  установщиков** — T4.1/T4.2. В T0.4 `JobObject` и `launch_elevated` реализованы и
  покрыты тестами/юнит-тестами, но в серверный цикл ещё не встроены.
- **Реальный UAC-запуск** не автоматизирован: `launch_elevated` проверен компиляцией и
  unit-тестами чистых функций (quoting, классификация ошибок, валидация входа); сам
  `ShellExecuteExW runas` в тестах не вызывается. Ручной смоук — T4.4.
- **Клиентского CLI для ручного подключения к pipe нет.** Для ручной проверки достаточно
  факта UAC-запроса и появления elevated процесса/pipe; полноценный клиент —
  `ElevationBroker` в T4.2.

## Манифест `requireAdministrator` и проверка

`apps/elevated-helper/helper.manifest` подключается через `helper.rc`:

```rc
#define RT_MANIFEST 24
1 RT_MANIFEST "helper.manifest"
```

`build.rs` вызывает `embed_resource::compile("helper.rc", embed_resource::NONE)
.manifest_required()`. `embed-resource 3` сам находит `rc.exe` из Windows SDK (через
реестр/`vswhere`, без Developer Command Prompt) и линкует ресурс только в бинарные таргеты
(`cargo:rustc-link-arg-bins`), поэтому тестовые бинарники не получают
`requireAdministrator`; у `[[bin]] wingui-helper` дополнительно стоит `test = false`.

Manifest: `requestedExecutionLevel level="requireAdministrator" uiAccess="false"`,
`supportedOS` Win10/11 (`{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}`), `dpiAware = true`
(+ `dpiAwareness = PerMonitorV2, PerMonitor`).

Проверка встроенного манифеста (выполнено в T0.4, `mt.exe` найден в
`C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\mt.exe`):

```powershell
cargo build -p wingui-helper
$exe = (Resolve-Path .\target\debug\wingui-helper.exe).Path
& 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\mt.exe' "-inputresource:$exe;#1" "-out:$env:TEMP\wingui-helper.manifest"
Get-Content "$env:TEMP\wingui-helper.manifest"   # requireAdministrator, supportedOS, dpiAware
# или без mt.exe:
Select-String -Path $exe -Pattern 'requireAdministrator' -Encoding utf8
```

## Ручной запуск elevated helper (manual, требует UAC)

> В T0.4 этот шаг **не выполнялся**. Запуск `wingui-helper.exe` из обычной консоли
> (`& .\target\debug\wingui-helper.exe ...`) завершится ошибкой 740 «требуется
> повышение прав»; для ручной проверки нужен `Start-Process -Verb RunAs` и подтверждение
> UAC пользователем.

```powershell
cargo build -p wingui-helper

$bytes = [byte[]]::new(32)
[System.Security.Cryptography.RandomNumberGenerator]::Fill($bytes)
$nonce = -join ($bytes | ForEach-Object { $_.ToString('x2') })

$exe = (Resolve-Path .\target\debug\wingui-helper.exe).Path
Start-Process -FilePath $exe `
  -ArgumentList @('--pipe-name', 'wingui-helper-manual', '--nonce', $nonce, '--app-version', '0.1.0', '--idle-timeout-sec', '120') `
  -Verb RunAs
```

Ожидаемое поведение:

1. Появляется диалог UAC (ожидаемо; подтвердить вручную).
2. Запускается elevated `wingui-helper.exe` (проверить в Task Manager / Process Explorer:
   elevated, high integrity) и слушает `\\.\pipe\wingui-helper-manual`:
   `Get-ChildItem \\.\pipe\ | Where-Object Name -like 'wingui-helper*'`.
3. Без клиента helper завершается по idle-таймауту (120 с в примере, по умолчанию 600 с);
   до этого его можно остановить, закрыв консоль/процесс или отправив `Shutdown` от
   клиента (клиентского CLI в spike нет).
4. Отказ в UAC означает, что процесс не запущен; `launch_elevated` вернёт
   `LaunchError::Cancelled` (это проверяется unit-тестом классификации
   `HRESULT_FROM_WIN32(1223)`, без реального диалога).

## Проверки без elevation

```powershell
cargo test -p wingui-helper-proto -p wingui-platform-win -p wingui-helper
cargo clippy -p wingui-helper-proto -p wingui-platform-win -p wingui-helper --all-targets -- -D warnings
cargo build -p wingui-helper
```

- `helper-proto`: roundtrip всех сообщений, формат кадров, `TooLarge` по заголовку до
  чтения тела, нулевой кадр, битый JSON, EOF (заголовок/тело), несколько кадров подряд,
  handshake (успех, protocol/version/nonce-ошибки, порядок проверок), генерация nonce.
- `platform-win`: `resolve_pipe_path`; интеграция «сервер в фоне ↔ клиент» (handshake,
  Ping/Pong, обрыв и переподключение, неверный nonce → `Error` + закрытие, не-Hello
  первый кадр, таймаут connect, эксклюзивность имени pipe); Job Object (terminate и
  kill-on-close на `cmd /C ping ...`); `quote_args` (включая roundtrip через реальный
  `CommandLineToArgvW`), классификация ошибок `ShellExecuteExW`, валидация входа;
  SID текущего пользователя, `is_process_elevated()`.
- `wingui-helper`: парсинг аргументов; серверный цикл в том же процессе (handshake,
  Ping/Pong, `not_implemented` для Install/Uninstall/Upgrade/Cancel, Shutdown, ошибки
  handshake с закрытием соединения, переподключение, idle-таймаут без клиента и при
  молчащем клиенте, внешний shutdown).

## Открытые вопросы для T4.1/T4.2

- Версия приложения: выбран точный матч `app_version == helper_version`. Нужно ли
  разрешать расхождение patch-версии при совместимом протоколе — решить в T4.2 вместе с
  политикой обновления helper'а (архитектура §7: обновление только при пустой очереди и
  остановленном helper).
- `HelloAck.winget_version`: источник версии (COM `PackageManager`/CLI) и формат строки —
  T4.1.
- Поведение при `Cancel` для неизвестного/завершённого `job_id`, идемпотентность
  `Shutdown` при активном job'е — T4.1/T4.2 (в spike `Cancel` всегда
  `not_implemented`).
- Семантика idle-таймаута при активном job'е (в spike таймер общий на ожидание кадра;
  в T4.1 простой считается только без активных job'ов и при отсутствии heartbeat).
- Ограничение `install_location` и допустимые символы `OpSpec` (валидация на стороне
  helper'а до вызова winget) — T4.1.
- DACL/impersonation: точный набор ACE (интерактивный пользователь/Logon SID,
  Administrators, SYSTEM) и проверка подписанного PID `wingui.exe` — T4.1.
